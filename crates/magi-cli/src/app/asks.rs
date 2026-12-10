//! The questions a session has open. Several tools may be asking at once and the screen shows one
//! picker at a time, so they are kept here rather than in the slot a picker occupies: a second
//! question used to replace the first on screen, and the first was then waited on by a turn that
//! nobody could answer.

use super::{App, Picking};
use magi_proto::{Entry, HarnessEvent, ToolCallId};

fn id_of(event: &HarnessEvent) -> Option<&ToolCallId> {
    match event {
        HarnessEvent::PermissionAsked { id, .. } | HarnessEvent::Asked { id, .. } => Some(id),
        _ => None,
    }
}

fn tool_of(event: &HarnessEvent) -> Option<&str> {
    match event {
        HarnessEvent::PermissionAsked { tool, .. } | HarnessEvent::Asked { tool, .. } => Some(tool),
        _ => None,
    }
}

impl App {
    /// A question arrived, or was told again to a screen that has just attached. Kept either way,
    /// and shown unless another question is being answered.
    pub(super) fn ask_arrived(&mut self, event: HarnessEvent) {
        let Some(id) = id_of(&event).cloned() else {
            return;
        };
        if !self.asks.iter().any(|open| id_of(open) == Some(&id)) {
            self.asks.push(event);
        }
        if !self.picking.as_ref().is_some_and(Picking::blocking) {
            self.present(&id);
        }
    }

    /// Put one open question on screen. Whatever was showing stays open and can be come back to.
    pub fn present(&mut self, id: &ToolCallId) -> bool {
        let Some(event) = self
            .asks
            .iter()
            .find(|open| id_of(open) == Some(id))
            .cloned()
        else {
            return false;
        };
        match event {
            HarnessEvent::PermissionAsked {
                id,
                tool,
                action,
                offers,
                advice,
                ..
            } => {
                let offers = if offers.len() > 1 && !self.granted.is_empty() {
                    magi_tools::permit::Ledger::with(self.granted.clone()).offers_for(&action)
                } else {
                    offers
                };
                let mut tones = std::collections::BTreeMap::new();
                let choices = offers
                    .iter()
                    .map(|scope| {
                        let label = choice_label(scope, &action);
                        if matches!(scope, magi_proto::permit::Scope::Anything) {
                            tones.insert(label.clone(), magi_tui::picker::Tone::Broad);
                        }
                        magi_tui::picker::Choice {
                            value: label,
                            detail: commits_to(scope, &action),
                            ready: true,
                        }
                    })
                    .chain(std::iter::once(magi_tui::picker::Choice {
                        value: NO.to_owned(),
                        detail: "refuse this call".to_owned(),
                        ready: true,
                    }))
                    .collect();
                tones.insert(NO.to_owned(), magi_tui::picker::Tone::Danger);
                // Where the cursor starts is an answer in itself: on a call a second model
                // advised against, an enter pressed on the way past must not be a yes.
                let wary = advice.as_ref().is_some_and(|advice| !advice.safe);
                let mut picker = magi_tui::picker::Picker::new(
                    action_title(&tool, &action),
                    choices,
                    wary.then_some(NO),
                );
                picker.decision(magi_tui::picker::Decision {
                    label: "Permission".to_owned(),
                    subject: Some(subject_of(&action)),
                    advice: advice.as_ref().map(|advice| magi_tui::picker::Advice {
                        safe: advice.safe,
                        rule: advice.rule.clone(),
                        reason: advice.reason.clone(),
                    }),
                    queue: self.others_waiting(),
                    quick_keys: true,
                    escape_hint: Some("Esc deny".to_owned()),
                    tones,
                });
                self.overlay = Some(picker.into());
                self.asking_about = action;
                self.picking = Some(Picking::Permission { id, offers });
            }
            HarnessEvent::Asked {
                id,
                tool,
                question,
                options,
                detail,
                ..
            } => self.asked(id, &tool, &question, options, detail),
            _ => return false,
        }
        true
    }

    /// Shown in the header badge so one question on screen does not read as the only one waiting.
    fn others_waiting(&self) -> Option<String> {
        match self.asks.len() {
            0 | 1 => None,
            n => Some(format!("+{} waiting", n - 1)),
        }
    }

    /// A question was answered, or refused: forget it, drop any queued asks now covered by
    /// standing session grants, and show the next one still open.
    pub fn ask_settled(&mut self, id: &ToolCallId) {
        self.asks.retain(|open| id_of(open) != Some(id));
        self.prune_covered_asks();
        if let Some(next) = self.asks.first().and_then(id_of).cloned() {
            self.present(&next);
        }
    }

    /// Remove queued permission asks already covered by standing session grants (never touching
    /// forced-once asks). If the currently shown permission picker was covered, advance it.
    pub(super) fn prune_covered_asks(&mut self) {
        if self.granted.is_empty() || self.asks.is_empty() {
            return;
        }
        let ledger = magi_tools::permit::Ledger::with(self.granted.clone());
        let before = self.asks.len();
        self.asks.retain(|open| match open {
            HarnessEvent::PermissionAsked { action, offers, .. } if offers.len() > 1 => {
                !ledger.allows(action)
            }
            _ => true,
        });
        if self.asks.len() == before {
            return;
        }
        let active_pruned = match self.picking.as_ref() {
            Some(Picking::Permission { id, .. }) => {
                !self.asks.iter().any(|open| id_of(open) == Some(id))
            }
            _ => false,
        };
        if active_pruned {
            self.picking = None;
            self.overlay = None;
            if let Some(next) = self.asks.first().and_then(id_of).cloned() {
                self.present(&next);
            }
        }
    }

    /// The open question a tool call's row stands for. A question carries the tool's name and not
    /// the call's id, so they are paired in order: the nth unanswered call of a tool with the nth
    /// question that tool has open.
    #[must_use]
    pub fn ask_of(&self, call: &ToolCallId) -> Option<ToolCallId> {
        let (name, nth) = self
            .entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Tool { id, name, .. } if id == call => Some(name.clone()),
                _ => None,
            })
            .map(|name| {
                let nth = self
                    .entries
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Tool {
                            id,
                            name: other,
                            result: None,
                            ..
                        } if *other == name => Some(id),
                        _ => None,
                    })
                    .position(|id| id == call);
                (name, nth)
            })?;
        self.asks
            .iter()
            .filter(|open| tool_of(open) == Some(name.as_str()))
            .nth(nth?)
            .and_then(id_of)
            .cloned()
    }

    /// The tool calls with a question open, so their rows can say so: a row that is waiting on
    /// the person reads the same as one that is merely slow until something marks it.
    #[must_use]
    pub fn waiting_calls(&self) -> Vec<ToolCallId> {
        if self.asks.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Tool {
                    id, result: None, ..
                } => Some(id),
                _ => None,
            })
            .filter(|call| self.ask_of(call).is_some())
            .cloned()
            .collect()
    }

    /// A press on the row of a tool that is waiting for an answer brings its question up, whichever
    /// one was showing. Anywhere on the row: the whole line is what is waiting.
    pub fn ask_at(&mut self, row: u16) -> bool {
        if !self.live_rows.contains(&row) {
            return false;
        }
        let line = self.scrollback.hidden_above() + usize::from(row - self.live_rows.start);
        let Some(call) = self
            .stack
            .at(line)
            .and_then(|(nth, _)| self.stack.call(nth))
            .cloned()
        else {
            return false;
        };
        self.ask_of(&call).is_some_and(|ask| self.present(&ask))
    }
}

/// What a waiting row says, longest first: whichever fits in the padding the row ends with.
const MARKS: &[&str] = &[
    "◀ waiting on you — click to answer ",
    "◀ waiting — click ",
    "◀ ",
];

/// Say on a tool's row that it is waiting on the person. A row is padded to the full width, so
/// the words take the place of padding rather than following it off the edge of the screen.
pub fn marked(row: &mut ratatui::text::Line<'static>) {
    // A row set inside a block keeps the screen's column at its end, and the words sit on the fill.
    let filled = row.spans.iter().any(|span| span.style.bg.is_some());
    let margin = row
        .spans
        .last()
        .filter(|span| filled && span.style.bg.is_none() && span.content.trim().is_empty())
        .cloned();
    let mut spans = row.spans.clone();
    if margin.is_some() {
        spans.pop();
    }
    let ground = spans.last().and_then(|span| span.style.bg);
    // The padding may be several spans: whole ones that are nothing but space, and the tail of
    // the one before them.
    let mut padding = 0;
    for span in spans.iter().rev() {
        let spaces = span.content.chars().rev().take_while(|c| *c == ' ').count();
        padding += spaces;
        if spaces < span.content.chars().count() {
            break;
        }
    }
    let Some(mark) = MARKS.iter().find(|mark| mark.chars().count() < padding) else {
        return;
    };
    let mut take = mark.chars().count();
    while take > 0 {
        let Some(last) = spans.last_mut() else {
            return;
        };
        let held = last.content.chars().count();
        if held <= take {
            take -= held;
            spans.pop();
        } else {
            last.content = last
                .content
                .chars()
                .take(held - take)
                .collect::<String>()
                .into();
            take = 0;
        }
    }
    let mut style = ratatui::style::Style::default()
        .fg(magi_tui::colour::warning())
        .add_modifier(ratatui::style::Modifier::BOLD);
    if let Some(ground) = ground {
        style = style.bg(ground);
    }
    spans.push(ratatui::text::Span::styled(*mark, style));
    spans.extend(margin);
    row.spans = spans;
}

/// What a mode means, in the words a person is told it in when it changes.
pub(crate) fn said_of(mode: magi_proto::judging::Mode) -> &'static str {
    use magi_proto::judging::Mode;
    match mode {
        Mode::Ask => "you are asked about anything no rule allows",
        Mode::Plan => "read-only planning; writes are refused",
        Mode::Edits => "edits inside this directory go ahead, and you are asked about the rest",
        Mode::Architect => "edits run against a shadow checkpoint for diff review",
        Mode::Auto => {
            "a second model decides what no rule covers, and you are asked when it cannot; \
             `magi.deny` and `magi.ask` hold as ever"
        }
        Mode::Locked => "anything no rule allows is refused, not asked about",
    }
}

/// The answer that refuses, by the name every part of this file knows it by.
const NO: &str = "Deny";

fn action_title(tool: &str, action: &magi_proto::permit::Action) -> String {
    use magi_proto::permit::Action;
    match action {
        Action::Run { .. } if tool == "run" => "run".to_owned(),
        Action::Run { .. } => format!("{tool} \u{b7} run"),
        Action::Read { .. } if tool == "read" => "read file".to_owned(),
        Action::Read { .. } => format!("{tool} \u{b7} read"),
        Action::Write { .. } if tool == "write" => "write file".to_owned(),
        Action::Write { .. } => format!("{tool} \u{b7} write"),
        Action::Network { .. } if tool == "reach" => "network".to_owned(),
        Action::Network { .. } => format!("{tool} \u{b7} network"),
    }
}

pub(super) fn choice_label(
    scope: &magi_proto::permit::Scope,
    action: &magi_proto::permit::Action,
) -> String {
    use magi_proto::permit::{Action, Scope};
    match scope {
        Scope::Once => "Allow once".to_owned(),
        Scope::Exact => match action {
            Action::Read { .. } | Action::Write { .. } => "Allow this file".to_owned(),
            Action::Run { .. } => "Allow exact command".to_owned(),
            Action::Network { .. } => "Allow this host".to_owned(),
        },
        Scope::Directory { path } if path == action.subject() => match action {
            Action::Read { .. } | Action::Write { .. } => "Allow this file".to_owned(),
            Action::Network { .. } => "Allow this host".to_owned(),
            Action::Run { .. } => "Allow exact".to_owned(),
        },
        Scope::Directory { .. } => match action {
            Action::Network { .. } => "Allow host prefix".to_owned(),
            _ => "Allow folder".to_owned(),
        },
        Scope::Program { program } => format!("Allow `{program}`"),
        Scope::Command {
            program,
            subcommand,
        } => format!("Allow `{program} {subcommand}`"),
        Scope::Anything => match action {
            Action::Read { .. } => "Allow all reads".to_owned(),
            Action::Write { .. } => "Allow all writes".to_owned(),
            Action::Run { .. } => "Allow all runs".to_owned(),
            Action::Network { .. } => "Allow all network".to_owned(),
        },
    }
}

fn compact_path(path: &str, max_chars: usize) -> String {
    if path.chars().count() <= max_chars {
        return path.to_owned();
    }
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() <= 1 {
        let keep = max_chars.saturating_sub(1);
        let tail: String = path
            .chars()
            .rev()
            .take(keep)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return format!("\u{2026}{tail}");
    }
    let mut kept = Vec::new();
    let mut used = 2usize;
    for part in parts.iter().rev() {
        let add = part.chars().count() + usize::from(!kept.is_empty());
        if !kept.is_empty() && used + add > max_chars {
            break;
        }
        kept.push(*part);
        used += add;
    }
    kept.reverse();
    format!("\u{2026}/{}", kept.join("/"))
}

fn file_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

/// What each answer commits the person to, keeping the left column short and aligned.
fn commits_to(scope: &magi_proto::permit::Scope, action: &magi_proto::permit::Action) -> String {
    use magi_proto::permit::{Action, Scope};
    match scope {
        Scope::Once => "this call only".to_owned(),
        Scope::Exact => match action {
            Action::Read { path } | Action::Write { path } => {
                format!("{} \u{b7} this session", file_name(path))
            }
            Action::Run { .. } => "exact command \u{b7} this session".to_owned(),
            Action::Network { host } => format!("{host} \u{b7} this session"),
        },
        Scope::Directory { path } if path == action.subject() => match action {
            Action::Read { .. } | Action::Write { .. } => {
                format!("{} \u{b7} this session", file_name(path))
            }
            _ => format!("{} \u{b7} this session", compact_path(path, 34)),
        },
        Scope::Directory { path } => format!("{} \u{b7} this session", compact_path(path, 34)),
        Scope::Program { program } => format!("any {program} command \u{b7} this session"),
        Scope::Command {
            program,
            subcommand,
        } => format!("any {program} {subcommand} \u{b7} this session"),
        Scope::Anything => match action {
            Action::Read { .. } => "any file anywhere \u{b7} this session".to_owned(),
            Action::Write { .. } => "any write anywhere \u{b7} this session".to_owned(),
            Action::Run { .. } => "any command anywhere \u{b7} this session".to_owned(),
            Action::Network { .. } => "any host anywhere \u{b7} this session".to_owned(),
        },
    }
}

fn subject_of(action: &magi_proto::permit::Action) -> magi_tui::picker::Subject {
    use magi_proto::permit::Action;
    match action {
        Action::Run { command, .. } => magi_tui::picker::Subject::Command(command.clone()),
        Action::Read { path } | Action::Write { path } => {
            magi_tui::picker::Subject::Path(path.clone())
        }
        Action::Network { host } => magi_tui::picker::Subject::Host(host.clone()),
    }
}

#[cfg(test)]
#[path = "asks/tests.rs"]
mod tests;
