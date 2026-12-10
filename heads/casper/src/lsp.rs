//! Lightweight JSON-RPC 2.0 over stdio LSP client scoped to casper's process lifetime.
//! Configured via `casper.lsp` in Lua (`{ rust = { "rust-analyzer" }, ... }`); zero servers are
//! linked into Rust and all spawned children are reaped on drop.

use crate::paint::{Line, Role, Span};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_millis(2500);

/// One diagnostic returned by a language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: u64,
    pub col: u64,
    pub severity: u64,
    pub message: String,
}

impl Diagnostic {
    /// Severity label (`error`, `warn`, `info`, `hint`).
    #[must_use]
    pub const fn level(&self) -> &'static str {
        match self.severity {
            1 => "error",
            2 => "warn",
            3 => "info",
            _ => "hint",
        }
    }

    /// Role used to paint this diagnostic in `Ran::shown`.
    #[must_use]
    pub const fn role(&self) -> Role {
        match self.severity {
            1 => Role::Error,
            2 => Role::Warn,
            _ => Role::Muted,
        }
    }
}

struct LspSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    version: HashMap<String, i64>,
}

impl Drop for LspSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl LspSession {
    fn start(argv: &[String], root: &Path) -> Result<Self, String> {
        let Some((program, rest)) = argv.split_first() else {
            return Err("empty language server command".into());
        };
        let mut child = crate::jail::spawn_stdio(program, rest, root)
            .map_err(|e| format!("failed to start LSP `{program}`: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "LSP stdin unavailable".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "LSP stdout unavailable".to_owned())?;
        let mut session = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
            version: HashMap::new(),
        };
        let uri = file_uri(root);
        let id = session.send_request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": uri,
                "capabilities": {
                    "textDocument": {
                        "publishDiagnostics": {},
                        "diagnostic": { "dynamicRegistration": false }
                    }
                }
            }),
        )?;
        let _ = session.read_until_response(id, DEFAULT_TIMEOUT)?;
        session.send_notification("initialized", json!({}))?;
        Ok(session)
    }

    fn send_request(&mut self, method: &str, params: Value) -> Result<i64, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        write_frame(&mut self.stdin, &msg)?;
        Ok(id)
    }

    fn send_notification(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        write_frame(&mut self.stdin, &msg)
    }

    fn sync_file(&mut self, path: &Path, lang: &str) -> Result<String, String> {
        let uri = file_uri(path);
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let next = self.version.get(&uri).copied().unwrap_or(0) + 1;
        if next == 1 {
            self.send_notification(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": lang,
                        "version": next,
                        "text": text,
                    }
                }),
            )?;
        } else {
            self.send_notification(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": next },
                    "contentChanges": [{ "text": text }],
                }),
            )?;
        }
        self.version.insert(uri.clone(), next);
        Ok(uri)
    }

    fn diagnostics(&mut self, path: &Path, lang: &str) -> Result<Vec<Diagnostic>, String> {
        let uri = self.sync_file(path, lang)?;
        let id = self.send_request(
            "textDocument/diagnostic",
            json!({ "textDocument": { "uri": uri } }),
        )?;
        let (response, published) = self.read_until_response(id, DEFAULT_TIMEOUT)?;
        let mut items = parse_diagnostics(
            response
                .get("result")
                .and_then(|r| r.get("items"))
                .and_then(Value::as_array),
        );
        if items.is_empty() {
            for note in published {
                if note.get("uri").and_then(Value::as_str) == Some(uri.as_str()) {
                    items = parse_diagnostics(note.get("diagnostics").and_then(Value::as_array));
                }
            }
        }
        Ok(items)
    }

    fn position_query(
        &mut self,
        method: &str,
        path: &Path,
        lang: &str,
        line: u64,
        col: u64,
        extra: Value,
    ) -> Result<Value, String> {
        let uri = self.sync_file(path, lang)?;
        let mut params = json!({
            "textDocument": { "uri": uri },
            "position": {
                "line": line.saturating_sub(1),
                "character": col.saturating_sub(1),
            }
        });
        if let (Some(dst), Some(src)) = (params.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        let id = self.send_request(method, params)?;
        let (response, _) = self.read_until_response(id, DEFAULT_TIMEOUT)?;
        Ok(response.get("result").cloned().unwrap_or(Value::Null))
    }

    fn read_until_response(
        &mut self,
        target_id: i64,
        timeout: Duration,
    ) -> Result<(Value, Vec<Value>), String> {
        let deadline = Instant::now() + timeout;
        let mut published = Vec::new();
        while Instant::now() < deadline {
            let msg = read_frame(&mut self.stdout)?;
            if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && let Some(params) = msg.get("params")
            {
                published.push(params.clone());
            }
            if msg.get("id").and_then(Value::as_i64) == Some(target_id) {
                return Ok((msg, published));
            }
        }
        Err("LSP request timed out".into())
    }
}

static POOL: OnceLock<Mutex<HashMap<String, LspSession>>> = OnceLock::new();

fn pool() -> &'static Mutex<HashMap<String, LspSession>> {
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Resolve the language ID and server command for `path` from `casper.lsp` config.
#[must_use]
pub fn server_for(path: &Path, configured: Option<&Value>) -> Option<(String, Vec<String>)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let lang = match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "zig" => "zig",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" => "cpp",
        "lua" => "lua",
        "nix" => "nix",
        _ => return None,
    };
    if let Some(table) = configured.and_then(Value::as_object)
        && let Some(entry) = table.get(lang).or_else(|| table.get(&ext))
    {
        if let Some(arr) = entry.as_array() {
            let argv: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            if !argv.is_empty() {
                return Some((lang.to_owned(), argv));
            }
        } else if let Some(cmd) = entry.as_str()
            && !cmd.is_empty()
        {
            return Some((lang.to_owned(), vec![cmd.to_owned()]));
        }
    }
    None
}

/// Query diagnostics, definition, references, or hover for `path`.
pub fn query(
    action: &str,
    path: &Path,
    line: u64,
    col: u64,
    root: &Path,
    configured: Option<&Value>,
) -> Result<Value, String> {
    let (lang, argv) = server_for(path, configured).ok_or_else(|| {
        format!(
            "no LSP server configured in `casper.lsp` for {}",
            path.display()
        )
    })?;
    let key = format!("{}::{}", root.display(), lang);
    let mut guard = pool()
        .lock()
        .map_err(|_| "LSP pool lock poisoned".to_owned())?;
    if !guard.contains_key(&key) {
        let session = LspSession::start(&argv, root)?;
        guard.insert(key.clone(), session);
    }
    let Some(session) = guard.get_mut(&key) else {
        return Err("LSP session missing".into());
    };
    let result = match action {
        "diagnostics" => session.diagnostics(path, &lang).map(|diags| {
            let rows: Vec<Value> = diags
                .into_iter()
                .map(|d| {
                    json!({
                        "line": d.line,
                        "col": d.col,
                        "severity": d.level(),
                        "message": d.message,
                    })
                })
                .collect();
            json!({ "diagnostics": rows })
        }),
        "definition" => {
            session.position_query("textDocument/definition", path, &lang, line, col, json!({}))
        }
        "references" => session.position_query(
            "textDocument/references",
            path,
            &lang,
            line,
            col,
            json!({ "context": { "includeDeclaration": true } }),
        ),
        "hover" => session.position_query("textDocument/hover", path, &lang, line, col, json!({})),
        other => Err(format!(
            "unknown lsp action: {other} (expected diagnostics, definition, references, hover)"
        )),
    };
    if result.is_err() {
        guard.remove(&key);
    }
    result
}

/// Run post-edit diagnostics only when `casper.lsp` has an explicit server configured for `path`.
#[must_use]
pub fn post_edit_diagnostics(path: &Path, root: &Path) -> Vec<Diagnostic> {
    let configured = crate::setup::told("lsp");
    let Some((lang, argv)) = server_for(path, configured) else {
        return Vec::new();
    };
    let key = format!("{}::{}", root.display(), lang);
    let Ok(mut guard) = pool().lock() else {
        return Vec::new();
    };
    if !guard.contains_key(&key) {
        let Ok(session) = LspSession::start(&argv, root) else {
            return Vec::new();
        };
        guard.insert(key.clone(), session);
    }
    match guard.get_mut(&key).map(|s| s.diagnostics(path, &lang)) {
        Some(Ok(diags)) => diags.into_iter().take(20).collect(),
        _ => {
            guard.remove(&key);
            Vec::new()
        }
    }
}

/// Format diagnostics as plain text for `Ran::said` and painted rows for `Ran::shown`.
#[must_use]
pub fn format_diagnostics(path: &str, diagnostics: &[Diagnostic]) -> (String, Vec<Line>) {
    let mut text = format!("\n\nLSP diagnostics ({path}):");
    let mut lines = vec![vec![Span::new(
        Role::Title,
        format!("LSP diagnostics ({path})"),
    )]];
    for diag in diagnostics {
        let entry = format!(
            "  {}:{}: [{}] {}",
            diag.line,
            diag.col,
            diag.level(),
            diag.message
        );
        text.push('\n');
        text.push_str(&entry);
        lines.push(vec![
            Span::new(
                diag.role(),
                format!("  {}:{}: [{}] ", diag.line, diag.col, diag.level()),
            ),
            Span::new(Role::Text, diag.message.clone()),
        ]);
    }
    (text, lines)
}

fn parse_diagnostics(items: Option<&Vec<Value>>) -> Vec<Diagnostic> {
    let Some(items) = items else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let start = item.get("range")?.get("start")?;
            let line = start.get("line")?.as_u64()? + 1;
            let col = start.get("character")?.as_u64()? + 1;
            let severity = item.get("severity").and_then(Value::as_u64).unwrap_or(1);
            let message = item.get("message")?.as_str()?.trim().to_owned();
            Some(Diagnostic {
                line,
                col,
                severity,
                message,
            })
        })
        .collect()
}

fn file_uri(path: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    format!("file://{}", abs.display())
}

fn write_frame(writer: &mut impl Write, value: &Value) -> Result<(), String> {
    let body = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len()).map_err(|e| e.to_string())?;
    writer.write_all(&body).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

fn read_frame(reader: &mut impl BufRead) -> Result<Value, String> {
    let mut content_len: Option<usize> = None;
    let mut header = String::new();
    loop {
        header.clear();
        let n = reader.read_line(&mut header).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("LSP server closed stdout".into());
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.eq_ignore_ascii_case("Content-Length")
        {
            content_len = v.trim().parse::<usize>().ok();
        }
    }
    let len = content_len.ok_or_else(|| "missing Content-Length header".to_owned())?;
    if len > MAX_MESSAGE_BYTES {
        return Err("LSP message exceeds 4 MiB limit".into());
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
    serde_json::from_slice(&buf).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonrpc_frame_round_trips() {
        let mut buf = Vec::new();
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        write_frame(&mut buf, &msg).expect("write");
        let mut cursor = std::io::Cursor::new(buf);
        let got = read_frame(&mut cursor).expect("read");
        assert_eq!(got, msg);
    }

    #[test]
    fn resolves_configured_server_for_extension() {
        let cfg = json!({ "rust": ["rust-analyzer"], "py": "pyright-langserver" });
        assert_eq!(
            server_for(Path::new("src/main.rs"), Some(&cfg)),
            Some(("rust".into(), vec!["rust-analyzer".into()]))
        );
        assert_eq!(
            server_for(Path::new("app.py"), Some(&cfg)),
            Some(("python".into(), vec!["pyright-langserver".into()]))
        );
        assert_eq!(server_for(Path::new("src/main.rs"), None), None);
    }

    #[test]
    fn formats_diagnostics_for_both_faces() {
        let diags = vec![Diagnostic {
            line: 12,
            col: 5,
            severity: 1,
            message: "expected `;`".into(),
        }];
        let (said, shown) = format_diagnostics("src/lib.rs", &diags);
        assert!(said.contains("12:5: [error] expected `;`"));
        assert_eq!(shown.len(), 2);
    }
}
