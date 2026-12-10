//! Scoped lesson triggers parsed from an optional `[when: ...]` prefix on memory text.
//! Example: `[when: paths=*.nix,flake.nix tools=shell] always run nix flake check`

/// Path and tool trigger constraints extracted from a memory body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopeTrigger {
    pub paths: Vec<String>,
    pub tools: Vec<String>,
}

impl ScopeTrigger {
    /// Parse an optional leading `[when: paths=... tools=...]` header from `text`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim_start();
        let rest = trimmed.strip_prefix("[when:")?;
        let end = rest.find(']')?;
        let header = rest.get(..end)?.trim();
        let mut trigger = Self::default();
        for clause in header.split_whitespace() {
            if let Some(list) = clause
                .strip_prefix("paths=")
                .or_else(|| clause.strip_prefix("path="))
            {
                for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    trigger.paths.push(item.to_ascii_lowercase());
                }
            } else if let Some(list) = clause
                .strip_prefix("tools=")
                .or_else(|| clause.strip_prefix("tool="))
            {
                for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    trigger.tools.push(item.to_ascii_lowercase());
                }
            }
        }
        if trigger.paths.is_empty() && trigger.tools.is_empty() {
            None
        } else {
            Some(trigger)
        }
    }

    /// Return the memory body without its `[when: ...]` prefix.
    #[must_use]
    pub fn strip(text: &str) -> &str {
        let trimmed = text.trim_start();
        let Some(rest) = trimmed.strip_prefix("[when:") else {
            return text;
        };
        let Some(end) = rest.find(']') else {
            return text;
        };
        rest.get(end + 1..).unwrap_or(text).trim_start()
    }

    /// Whether `context_text` matches at least one configured path glob or tool token.
    #[must_use]
    pub fn matches(&self, context_text: &str) -> bool {
        if context_text.trim().is_empty() {
            return false;
        }
        let lower = context_text.to_ascii_lowercase();
        let tokens: Vec<&str> = lower
            .split(|c: char| {
                c.is_whitespace()
                    || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'' | '`')
            })
            .filter(|t| !t.is_empty())
            .collect();

        let path_hit = self.paths.iter().any(|pat| {
            tokens.iter().any(|tok| glob_match(pat, tok))
                || (!pat.contains('*') && lower.contains(pat.as_str()))
        });
        let tool_hit = self
            .tools
            .iter()
            .any(|tool| tokens.contains(&tool.as_str()));

        match (!self.paths.is_empty(), !self.tools.is_empty()) {
            (true, true) => path_hit || tool_hit,
            (true, false) => path_hit,
            (false, true) => tool_hit,
            (false, false) => true,
        }
    }
}

/// Simple wildcard matcher supporting `*` and `?` against a path or token.
fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_p: Option<usize> = None;
    let mut star_t: usize = 0;

    while ti < t.len() {
        match (p.get(pi), t.get(ti)) {
            (Some('*'), _) => {
                star_p = Some(pi);
                star_t = ti;
                pi += 1;
            }
            (Some('?'), Some(_)) => {
                pi += 1;
                ti += 1;
            }
            (Some(pc), Some(tc)) if pc == tc => {
                pi += 1;
                ti += 1;
            }
            _ => {
                if let Some(sp) = star_p {
                    pi = sp + 1;
                    star_t += 1;
                    ti = star_t;
                } else {
                    return false;
                }
            }
        }
    }
    while p.get(pi) == Some(&'*') {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_matches_path_and_tool_triggers() {
        let text = "[when: paths=*.nix,Cargo.toml tools=shell] always run oslo make verify";
        let trig = ScopeTrigger::parse(text).expect("trigger");
        assert_eq!(trig.paths, vec!["*.nix", "cargo.toml"]);
        assert_eq!(trig.tools, vec!["shell"]);
        assert_eq!(ScopeTrigger::strip(text), "always run oslo make verify");

        assert!(trig.matches("edit flake.nix to add a check"));
        assert!(trig.matches("update Cargo.toml dependencies"));
        assert!(trig.matches("run shell command"));
        assert!(!trig.matches("refactor src/main.rs formatting"));
    }
}
