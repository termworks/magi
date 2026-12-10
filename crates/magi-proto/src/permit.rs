//! Tool permission actions, scopes, and standing grants.

use serde::{Deserialize, Serialize};

/// Something a tool is about to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Action {
    Read {
        path: String,
    },
    Write {
        path: String,
    },
    Run {
        command: String,
        /// Its first word, which is what a person judges it by.
        program: String,
    },
    Network {
        host: String,
    },
}

impl Action {
    #[must_use]
    pub fn verb(&self) -> &'static str {
        match self {
            Self::Read { .. } => "read",
            Self::Write { .. } => "write",
            Self::Run { .. } => "run",
            Self::Network { .. } => "reach",
        }
    }

    #[must_use]
    pub fn subject(&self) -> &str {
        match self {
            Self::Read { path } | Self::Write { path } => path,
            Self::Run { command, .. } => command,
            Self::Network { host } => host,
        }
    }
}

/// How widely an answer applies, narrowest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Scope {
    /// This exact action, this once.
    Once,
    /// This exact path, or this exact command line.
    Exact,
    Directory {
        path: String,
    },
    Program {
        program: String,
    },
    Command {
        program: String,
        subcommand: String,
    },
    Anything,
}

impl Scope {
    #[must_use]
    pub fn label(&self, action: &Action) -> String {
        match self {
            Self::Once => "just this once".to_owned(),
            Self::Exact => match action {
                Action::Read { .. } | Action::Write { .. } => "this file, from now on".to_owned(),
                Action::Run { .. } => "this exact command, from now on".to_owned(),
                Action::Network { .. } => "this host, from now on".to_owned(),
            },
            // A directory whose path *is* what was asked about is the file itself, and
            // "anything under /etc/hostname" reads as a wider grant than it is.
            Self::Directory { path } if path == action.subject() => match action {
                Action::Read { .. } | Action::Write { .. } => "just this file".to_owned(),
                _ => format!("just {path}"),
            },
            Self::Directory { path } => format!("anything under {path}"),
            Self::Program { program } => format!("any `{program}` command"),
            Self::Command {
                program,
                subcommand,
            } => format!("any `{program} {subcommand}` command"),
            Self::Anything => format!("anything this session can {}", action.verb()),
        }
    }
}

/// How long an answer lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifetime {
    Session,
    /// Written down, and honoured next time.
    Always,
}

/// What was decided about one request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Decision {
    Allow {
        scope: Scope,
        lifetime: Lifetime,
    },
    /// Refused. The tool is told, and the model reads it as a result.
    Deny,
}

/// A standing permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub verb: String,
    pub scope: Scope,
}

impl Grant {
    #[must_use]
    pub fn covers(&self, action: &Action) -> bool {
        // Leave to write somewhere is leave to read it: whoever may replace a file has nothing
        // left to be kept from in it. Never the other way round.
        let reads_under_write = self.verb == "write" && matches!(action, Action::Read { .. });
        if self.verb != action.verb() && !reads_under_write {
            return false;
        }
        if matches!(action, Action::Network { host } if host.is_empty()) {
            return false;
        }
        match &self.scope {
            // Never stored: it was spent on the call that asked.
            Scope::Once => false,
            Scope::Anything => true,
            Scope::Exact => false,
            // A host belongs here as well as a path: a socket lives at a path, and "any socket
            // under this directory" is the useful width.
            Scope::Directory { path } => match action {
                Action::Read { path: at } | Action::Write { path: at } => under(at, path),
                Action::Network { host } => reaches(host, path),
                Action::Run { .. } => false,
            },
            Scope::Program { program } => match action {
                Action::Run {
                    program: p,
                    command,
                } => p == program && !chains(command) && !assigns(command),
                _ => false,
            },
            Scope::Command {
                program,
                subcommand,
            } => match action {
                Action::Run {
                    program: p,
                    command,
                } => {
                    p == program
                        && !chains(command)
                        && !assigns(command)
                        && first_subcommand(command).as_deref() == Some(subcommand.as_str())
                }
                _ => false,
            },
        }
    }

    /// Whether this rule names `action` for deny/ask matching across chained commands.
    #[must_use]
    pub fn names(&self, action: &Action) -> bool {
        if self.verb != action.verb() {
            return false;
        }
        match (&self.scope, action) {
            (Scope::Anything, _) => true,
            (Scope::Program { program }, Action::Run { command, .. }) => words(command)
                .iter()
                .any(|word| word.rsplit('/').next().unwrap_or(word) == program),
            (
                Scope::Command {
                    program,
                    subcommand,
                },
                Action::Run { command, .. },
            ) => {
                let tokens = words(command);
                tokens.first().is_some_and(|w| {
                    w.rsplit('/').next().unwrap_or(w) == program
                        && first_subcommand(command).as_deref() == Some(subcommand.as_str())
                })
            }
            (Scope::Directory { path }, Action::Read { path: at } | Action::Write { path: at }) => {
                under(at, path)
            }
            (Scope::Directory { path }, Action::Network { host }) => reaches(host, path),
            _ => false,
        }
    }

    /// Whether this grant is at least as wide as `other`.
    #[must_use]
    pub fn allows(&self, other: &Grant) -> bool {
        // As in `covers`: whoever may write somewhere may hand down leave to read it.
        if self.verb != other.verb && !(self.verb == "write" && other.verb == "read") {
            return false;
        }
        match (&self.scope, &other.scope) {
            (Scope::Anything, _) => true,
            (Scope::Directory { path }, Scope::Directory { path: inner }) => under(inner, path),
            (Scope::Program { program }, Scope::Program { program: inner }) => program == inner,
            (Scope::Program { program }, Scope::Command { program: inner, .. }) => program == inner,
            (
                Scope::Command {
                    program,
                    subcommand,
                },
                Scope::Command {
                    program: inner_p,
                    subcommand: inner_s,
                },
            ) => program == inner_p && subcommand == inner_s,
            _ => false,
        }
    }
}

/// Keep only the requested grants covered by `held`.
#[must_use]
pub fn narrow(held: &[Grant], requested: &[Grant]) -> Vec<Grant> {
    requested
        .iter()
        .filter(|want| held.iter().any(|have| have.allows(want)))
        .cloned()
        .collect()
}

/// Whether a command line contains shell chaining or expansion metacharacters.
#[must_use]
pub fn chains(command: &str) -> bool {
    let mut quote = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('"'), '\\') | (None, '\\') => {
                chars.next();
            }
            (Some('"'), '$' | '`') => return true,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, ';' | '&' | '|' | '`' | '$' | '(' | ')' | '<' | '>' | '\n') => return true,
            (None, _) => {}
        }
    }
    quote.is_some()
}

/// One argument as a shell would read it back verbatim: bare when nothing in it is special,
/// otherwise in single quotes. What an argument-vector transport shows and is judged by.
#[must_use]
pub fn quoted(argument: &str) -> String {
    let plain = !argument.is_empty()
        && argument
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if plain {
        argument.to_owned()
    } else {
        format!("'{}'", argument.replace('\'', "'\\''"))
    }
}

/// Return the first non-flag positional token after the program word.
fn first_subcommand(command: &str) -> Option<String> {
    let mut tokens = words(command).into_iter().skip(1);
    while let Some(tok) = tokens.next() {
        if tok == "--" {
            return tokens.next();
        }
        if tok.starts_with('-') {
            if matches!(tok.as_str(), "-C" | "-c" | "-f" | "--manifest-path") {
                let _ = tokens.next();
            }
            continue;
        }
        return Some(tok);
    }
    None
}

/// Whether a command line begins by assigning a variable, `PATH=/tmp/x git …`: the program it
/// names then runs with what the assignment changed, so no program grant covers it.
#[must_use]
pub fn assigns(command: &str) -> bool {
    command.split_whitespace().next().is_some_and(|word| {
        word.split_once('=').is_some_and(|(name, _)| {
            name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    })
}

/// The words of a command line as a shell would see the program names in them: split at
/// whitespace and at what chains commands, with quotes and backslashes taken out of each, so
/// `"rm"`, `\rm` and the payload of `sh -c 'rm …'` all read as `rm`.
#[must_use]
pub fn words(command: &str) -> Vec<String> {
    command
        .split(|c: char| c.is_whitespace() || ";&|`$()<>".contains(c))
        .map(|word| word.chars().filter(|c| !"'\"\\".contains(*c)).collect())
        .filter(|word: &String| !word.is_empty())
        .collect()
}

/// Whether a command line names its programs in a way [`words`] cannot read for certain: a
/// variable, a substitution, ANSI-C quoting, a glob, or an `eval`.
#[must_use]
pub fn ambiguous(command: &str) -> bool {
    command.contains(['$', '`', '*', '?', '[', '{'])
        || words(command)
            .iter()
            .any(|word| matches!(word.as_str(), "eval" | "exec" | "source" | "."))
}

/// Whether a network grant over `root` reaches `host`. Neither may be empty: an empty root is
/// every host there is, and an empty host is nowhere anybody could be asked about.
fn reaches(host: &str, root: &str) -> bool {
    !host.is_empty() && !root.trim_end_matches('/').is_empty() && under(host, root)
}

/// Whether `path` is inside `root`.
///
/// Textual, on already-resolved paths: the tool has normalised its argument before asking, and a
/// grant that re-resolved it could answer about a different file from the one being opened.
#[must_use]
pub fn under(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return true;
    }
    path == root || path.starts_with(&format!("{root}/"))
}

#[cfg(test)]
#[path = "permit/tests.rs"]
mod tests;
