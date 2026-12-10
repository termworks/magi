//! Prompt submission, mid-turn steering, inline `!cmd` execution, and backgrounding helpers.

use super::crewing::direct;
use crate::app::App;
use magi_proto::UiCommand;
use tokio::sync::mpsc;

/// Submit a normal prompt (or expand inline `!cmd` shell execution locally via casper).
pub(super) async fn submit(
    app: &mut App,
    command_tx: &mpsc::Sender<UiCommand>,
    seat: &magi_host::system::Seat,
    project: &str,
    text: String,
) {
    let saved = text.clone();
    tokio::task::spawn_blocking(move || crate::history::remember(&saved));

    if let Some(shell_cmd) = text.trim_start().strip_prefix('!') {
        let cmd = shell_cmd.trim();
        if !cmd.is_empty() {
            run_inline_shell(app, cmd).await;
            return;
        }
    }

    let mut aside = if magi_tui::trigger::named(&text, magi_tui::trigger::Trigger::Instance)
        .is_empty()
    {
        String::new()
    } else {
        let mind = app.mind.clone();
        let prompt_text = text.clone();
        let proj = project.to_owned();
        tokio::task::spawn_blocking(move || crate::melchior::briefing(&mind, &prompt_text, &proj))
            .await
            .unwrap_or_default()
    };

    if let Some(slices) = resolve_line_ranges(&text).await {
        if !aside.is_empty() {
            aside.push_str("\n\n");
        }
        aside.push_str(&slices);
    }

    if let Some(inline_ctx) = app.inline_shell_context.take() {
        if !aside.is_empty() {
            aside.push_str("\n\n");
        }
        aside.push_str(&inline_ctx);
    }

    let aside = if app.attached.is_none() {
        seat.remind(aside)
    } else {
        aside
    };
    direct(
        app,
        command_tx,
        UiCommand::SubmitPrompt {
            text,
            aside,
            images: Vec::new(),
        },
    )
    .await;
}

/// Queue a mid-turn steering message on the host while a turn is active.
pub(super) async fn steer(app: &mut App, command_tx: &mpsc::Sender<UiCommand>, text: String) {
    let saved = text.clone();
    tokio::task::spawn_blocking(move || crate::history::remember(&saved));
    direct(app, command_tx, UiCommand::Steer { text }).await;
}

/// On Esc/Interrupt: pop the last queued steering message back into the editor if present;
/// otherwise interrupt the active turn.
pub(super) async fn interrupt_or_pop_steering(app: &mut App, command_tx: &mpsc::Sender<UiCommand>) {
    if let Some(last) = app.steering.pop() {
        let remaining = app.steering.clone();
        direct(app, command_tx, UiCommand::ClearSteering).await;
        for msg in remaining {
            direct(app, command_tx, UiCommand::Steer { text: msg }).await;
        }
        if app.editor.is_blank() {
            app.editor.insert_str(&last);
            app.modal.insert();
        }
        return;
    }
    direct(app, command_tx, UiCommand::Interrupt).await;
}

/// Background a slow active call/session by notifying the user while leaving the turn running.
pub(super) fn background(app: &mut App) {
    if app.is_busy() {
        app.show_notice(
            "Running in background — keep typing to queue steering, or press Alt+. / :agents to switch sessions."
                .to_owned(),
        );
    }
}

/// Run `balthasar consolidate --now --json` off the UI thread and report the summary.
pub(super) async fn dream(app: &mut App) {
    let result = tokio::task::spawn_blocking(|| {
        let out = std::process::Command::new("balthasar")
            .args(["consolidate", "--now", "--json"])
            .output()
            .map_err(|e| format!("failed to run balthasar consolidate: {e}"))?;
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("unreadable balthasar reply: {e}"))?;
        if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
            let err = reply
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("consolidation refused");
            return Err(err.to_owned());
        }
        let row = reply
            .get("result")
            .and_then(serde_json::Value::as_array)
            .and_then(|rows| rows.first())
            .cloned()
            .unwrap_or_default();
        let promoted = row.get("promoted").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let reinforced = row.get("reinforced").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let decayed = row.get("decayed").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let swept = row.get("swept").and_then(serde_json::Value::as_u64).unwrap_or(0);
        Ok::<String, String>(format!(
            "balthasar dream complete: {promoted} promoted, {reinforced} reinforced, {decayed} decayed, {swept} swept."
        ))
    })
    .await
    .unwrap_or_else(|e| Err(format!("dream task failed: {e}")));
    match result {
        Ok(msg) => app.show_notice(msg),
        Err(why) => app.show_notice(format!(":dream: {why}")),
    }
}

/// Submit an approval-gated workflow skill distillation prompt (`:learn [name]`).
pub(super) async fn learn(
    app: &mut App,
    command_tx: &mpsc::Sender<UiCommand>,
    name: Option<String>,
) {
    let target = name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("<short-lowercase-name>");
    let text = format!(
        "Distill the reusable workflow or corrected procedure from this session into a candidate \
         `.magi/skills/{target}/SKILL.md` file with valid `---` frontmatter (`name` and `description` only). \
         Show the full draft and ask for explicit approval before writing the file. Keep it purely instructional data."
    );
    direct(
        app,
        command_tx,
        UiCommand::SubmitPrompt {
            text,
            aside: String::new(),
            images: Vec::new(),
        },
    )
    .await;
}

/// Execute `!cmd` locally via casper's `shell` tool, display output in a notice, and stage it for the next turn.
async fn run_inline_shell(app: &mut App, cmd: &str) {
    let command = cmd.to_owned();
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let result = tokio::task::spawn_blocking(move || invoke_casper_shell(&command, &cwd))
        .await
        .unwrap_or_else(|e| Err(format!("inline shell task failed: {e}")));
    match result {
        Ok(output) => {
            let trimmed = output.trim_end();
            let preview = if trimmed.is_empty() {
                format!("$ {cmd}\n(no output)")
            } else {
                format!("$ {cmd}\n{trimmed}")
            };
            app.show_notice(preview.clone());
            let entry = format!("Inline shell command run by the user:\n```sh\n{preview}\n```");
            match app.inline_shell_context.as_mut() {
                Some(existing) => {
                    existing.push_str("\n\n");
                    existing.push_str(&entry);
                }
                None => app.inline_shell_context = Some(entry),
            }
        }
        Err(why) => {
            app.show_notice(format!("!{cmd}: {why}"));
        }
    }
}

fn invoke_casper_shell(command: &str, cwd: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let payload = serde_json::json!({
        "tool": "shell",
        "args": { "command": command },
        "cwd": cwd,
    });
    let mut child = Command::new("casper")
        .args(["run", "shell", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run casper: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        stdin.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("casper returned unreadable output: {e}"))?;
    if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        let err = reply
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("shell refused");
        return Err(err.to_owned());
    }
    let said = reply
        .get("result")
        .and_then(serde_json::Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("said"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    Ok(said.to_owned())
}

/// Extract `@path:start-end` mentions from `text` and read bounded line ranges via casper `read`.
pub(crate) fn parse_line_ranges(text: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let Some(token) = raw.strip_prefix('@') else {
            continue;
        };
        let cleaned = token.trim_end_matches(['.', ',', ';', '!', '?', ')', ']', '}']);
        let Some((path, span)) = cleaned.rsplit_once(':') else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        let span = span
            .strip_prefix('L')
            .or_else(|| span.strip_prefix('l'))
            .unwrap_or(span);
        let parsed = if let Some((a, b)) = span.split_once('-') {
            let b = b
                .strip_prefix('L')
                .or_else(|| b.strip_prefix('l'))
                .unwrap_or(b);
            match (a.parse::<usize>(), b.parse::<usize>()) {
                (Ok(start), Ok(end)) if start >= 1 && end >= start => Some((start, end)),
                _ => None,
            }
        } else if let Ok(line) = span.parse::<usize>()
            && line >= 1
        {
            Some((line, line))
        } else {
            None
        };
        if let Some((start, end)) = parsed {
            let capped_end = end.min(start.saturating_add(400));
            let entry = (path.to_owned(), start, capped_end);
            if !out.contains(&entry) && out.len() < 8 {
                out.push(entry);
            }
        }
    }
    out
}

async fn resolve_line_ranges(text: &str) -> Option<String> {
    let specs = parse_line_ranges(text);
    if specs.is_empty() {
        return None;
    }
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let mut sections = Vec::new();
        for (path, start, end) in specs {
            if let Ok(text) = read_range_via_casper(&path, start, end, &cwd)
                && !text.is_empty()
            {
                sections.push(format!("Attached slice `@{path}:{start}-{end}`:\n{text}"));
            }
        }
        (!sections.is_empty()).then(|| sections.join("\n\n"))
    })
    .await
    .ok()
    .flatten()
}

fn read_range_via_casper(
    path: &str,
    start: usize,
    end: usize,
    cwd: &str,
) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let limit = end.saturating_sub(start).saturating_add(1);
    let payload = serde_json::json!({
        "tool": "read",
        "args": { "path": path, "offset": start, "limit": limit },
        "cwd": cwd,
    });
    let mut child = Command::new("casper")
        .args(["run", "read", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        stdin.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let reply: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err("read refused".to_owned());
    }
    let said = reply
        .get("result")
        .and_then(serde_json::Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("said"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    Ok(said.to_owned())
}

#[cfg(test)]
mod tests {
    use super::parse_line_ranges;

    #[test]
    fn parses_file_line_ranges_and_single_lines() {
        assert_eq!(
            parse_line_ranges("check @src/lib.rs:10-40 and @src/main.rs:L5-L12, plus @a.rs:9."),
            vec![
                ("src/lib.rs".into(), 10, 40),
                ("src/main.rs".into(), 5, 12),
                ("a.rs".into(), 9, 9),
            ]
        );
        assert!(parse_line_ranges("plain @src/lib.rs without range").is_empty());
        assert!(parse_line_ranges("bad @src/lib.rs:50-10").is_empty());
    }
}
