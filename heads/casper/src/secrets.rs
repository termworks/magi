//! Secret-boundary credential resolution and deterministic leak scanning for tool output
//! and outbound HTTP requests.

struct Pattern {
    label: &'static str,
    prefix: &'static str,
    min_tail: usize,
}

const TOKEN_PATTERNS: &[Pattern] = &[
    Pattern {
        label: "anthropic_key",
        prefix: "sk-ant-",
        min_tail: 20,
    },
    Pattern {
        label: "openrouter_key",
        prefix: "sk-or-v1-",
        min_tail: 24,
    },
    Pattern {
        label: "openai_key",
        prefix: "sk-proj-",
        min_tail: 20,
    },
    Pattern {
        label: "github_pat",
        prefix: "github_pat_",
        min_tail: 20,
    },
    Pattern {
        label: "github_token",
        prefix: "ghp_",
        min_tail: 20,
    },
    Pattern {
        label: "github_oauth",
        prefix: "gho_",
        min_tail: 20,
    },
    Pattern {
        label: "aws_access_key",
        prefix: "AKIA",
        min_tail: 16,
    },
    Pattern {
        label: "slack_token",
        prefix: "xoxb-",
        min_tail: 20,
    },
    Pattern {
        label: "slack_token",
        prefix: "xoxp-",
        min_tail: 20,
    },
    Pattern {
        label: "stripe_key",
        prefix: "sk_live_",
        min_tail: 20,
    },
    Pattern {
        label: "stripe_key",
        prefix: "rk_live_",
        min_tail: 20,
    },
];

/// Scan `text` for private keys and known secret token formats, replacing them with
/// `[REDACTED:<label>]` and returning the redacted text plus matched labels.
#[must_use]
pub fn redact_leaks(text: &str) -> (String, Vec<&'static str>) {
    let mut current = text.to_owned();
    let mut found = Vec::new();

    if current.contains("PRIVATE KEY-----") {
        let (next, hit) = redact_pem_blocks(&current);
        if hit {
            current = next;
            found.push("private_key");
        }
    }

    for pattern in TOKEN_PATTERNS {
        if !current.contains(pattern.prefix) {
            continue;
        }
        let (next, hit) = redact_prefixed(&current, pattern);
        if hit {
            current = next;
            if !found.contains(&pattern.label) {
                found.push(pattern.label);
            }
        }
    }

    (current, found)
}

/// Whether `text` contains any detectable secret or private key material.
#[must_use]
pub fn has_leak(text: &str) -> bool {
    !redact_leaks(text).1.is_empty()
}

/// Resolve a named secret at the outbound HTTP edge via `oslo secret` without exposing it to env
/// or model context.
pub fn resolve_named(name: &str) -> Result<String, String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err("invalid secret name".into());
    }
    let out = crate::jail::run_tied("oslo", &["secret", "get", name], None, &[])
        .map_err(|e| format!("failed to resolve secret `{name}` via oslo: {e}"))?;
    if !out.status.success() {
        return Err(format!("secret `{name}` could not be resolved"));
    }
    let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if value.is_empty() {
        return Err(format!("secret `{name}` is empty"));
    }
    Ok(value)
}

fn redact_pem_blocks(text: &str) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut hit = false;
    while let Some(start) = rest.find("-----BEGIN ") {
        let after_begin = rest.get(start..).unwrap_or_default();
        let Some(header_end) = after_begin.find("PRIVATE KEY-----") else {
            out.push_str(rest);
            return (out, hit);
        };
        out.push_str(rest.get(..start).unwrap_or_default());
        let search_from = header_end + "PRIVATE KEY-----".len();
        let tail = after_begin.get(search_from..).unwrap_or_default();
        if let Some(end_marker) = tail.find("-----END ")
            && let Some(end_line) = tail
                .get(end_marker..)
                .and_then(|s| s.find("PRIVATE KEY-----"))
        {
            out.push_str("[REDACTED:private_key]");
            let advance = search_from + end_marker + end_line + "PRIVATE KEY-----".len();
            rest = after_begin.get(advance..).unwrap_or_default();
            hit = true;
        } else {
            out.push_str("[REDACTED:private_key]");
            return (out, true);
        }
    }
    out.push_str(rest);
    (out, hit)
}

fn redact_prefixed(text: &str, pattern: &Pattern) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut hit = false;
    while let Some(pos) = rest.find(pattern.prefix) {
        let before_ok = pos == 0
            || rest
                .get(..pos)
                .and_then(|s| s.chars().next_back())
                .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        let after = rest.get(pos + pattern.prefix.len()..).unwrap_or_default();
        let tail_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            .count();
        if before_ok && tail_len >= pattern.min_tail {
            out.push_str(rest.get(..pos).unwrap_or_default());
            out.push_str(&format!("[REDACTED:{}]", pattern.label));
            rest = after.get(tail_len..).unwrap_or_default();
            hit = true;
        } else {
            let step = pos + pattern.prefix.len();
            out.push_str(rest.get(..step).unwrap_or_default());
            rest = rest.get(step..).unwrap_or_default();
        }
    }
    out.push_str(rest);
    (out, hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_and_pem_private_keys_without_touching_normal_text() {
        let sample = "token=ghp_1234567890abcdefghij123456 and ok=hello";
        let (clean, labels) = redact_leaks(sample);
        assert_eq!(clean, "token=[REDACTED:github_token] and ok=hello");
        assert_eq!(labels, vec!["github_token"]);

        let pem = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nabc123\n-----END OPENSSH PRIVATE KEY-----\nafter";
        let (clean_pem, pem_labels) = redact_leaks(pem);
        assert_eq!(clean_pem, "before\n[REDACTED:private_key]\nafter");
        assert_eq!(pem_labels, vec!["private_key"]);

        let plain = "fn main() { println!(\"hello\"); }";
        let (unchanged, none) = redact_leaks(plain);
        assert_eq!(unchanged, plain);
        assert!(none.is_empty());
    }
}
