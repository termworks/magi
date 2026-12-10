use serde::{Deserialize, Serialize};
use std::io::{Error, ErrorKind, Result};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub path: String,
    #[serde(default)]
    pub operation: Operation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<Guard>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    #[default]
    Observe,
    Presence,
    Read {
        offset: usize,
        limit: usize,
    },
    Replace {
        content: String,
    },
    Edit {
        old_text: String,
        new_text: String,
    },
    Create {
        content: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guard {
    pub revision_contract: u16,
    pub expected_revision: String,
    pub mutation_id: String,
}

impl Request {
    pub fn validate(&self) -> Result<()> {
        if self.path.is_empty()
            || self.path.len() > 4096
            || self.path.as_bytes().contains(&0)
            || self.path.ends_with('/')
        {
            return Err(invalid("native file path must be one bounded file path"));
        }
        if let Operation::Read { offset, limit } = self.operation
            && (offset == 0 || limit == 0 || limit > 5000)
        {
            return Err(invalid("native read range is outside its bounds"));
        }
        if matches!(
            self.operation,
            Operation::Observe | Operation::Presence | Operation::Read { .. }
        ) {
            return if self.guard.is_none() {
                Ok(())
            } else {
                Err(invalid("observation cannot carry a mutation guard"))
            };
        }
        let guard = self
            .guard
            .as_ref()
            .ok_or_else(|| invalid("native mutation needs a complete guard"))?;
        if guard.revision_contract != 1
            || guard.mutation_id.is_empty()
            || guard.mutation_id.len() > 128
            || !guard
                .mutation_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(invalid("unsupported native mutation guard or identity"));
        }
        if matches!(self.operation, Operation::Create { .. }) {
            if guard.expected_revision != "absent" {
                return Err(invalid("creation requires an absent precondition"));
            }
        } else {
            revision(&guard.expected_revision)?;
        }
        match &self.operation {
            Operation::Replace { content } | Operation::Create { content } => text(content),
            Operation::Edit { old_text, new_text } => {
                text(old_text)?;
                text(new_text)?;
                if old_text.is_empty() {
                    return Err(invalid("native edit requires nonempty exact old_text"));
                }
                Ok(())
            }
            Operation::Observe | Operation::Presence | Operation::Read { .. } => Ok(()),
        }
    }

    pub(super) fn content(&self, source: Option<&str>) -> Result<String> {
        let value = match &self.operation {
            Operation::Replace { content } | Operation::Create { content } => content.clone(),
            Operation::Edit { old_text, new_text } => {
                let source =
                    source.ok_or_else(|| invalid("native edit needs an existing snapshot"))?;
                if let Some(first) = source.find(old_text) {
                    if source.rfind(old_text) != Some(first) {
                        return Err(invalid("old_text is not unique in the complete source"));
                    }
                    source.replacen(old_text, new_text, 1)
                } else {
                    unique_normalized_replace(source, old_text, new_text)?
                }
            }
            Operation::Observe | Operation::Presence | Operation::Read { .. } => {
                return Err(invalid("observation is not a mutation"));
            }
        };
        text(&value)?;
        Ok(value)
    }
}

pub(super) fn revision(value: &str) -> Result<()> {
    let digest = value
        .strip_prefix("cfr1:")
        .ok_or_else(|| invalid("unsupported native revision algorithm"))?;
    crate::files::locking::Key::from_wire(digest).map(|_| ())
}

fn text(value: &str) -> Result<()> {
    if value.len() >= crate::source::EDIT_BYTES || value.as_bytes().contains(&0) {
        return Err(invalid(
            "native mutation text must be UTF-8 without NUL and smaller than 1 MiB",
        ));
    }
    Ok(())
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

/// Deterministic fallback for `edit`: match `old_text` after trailing-whitespace normalization,
/// then indentation-trimmed normalization, replacing strictly when the match is unique.
fn unique_normalized_replace(source: &str, old_text: &str, new_text: &str) -> Result<String> {
    if let Some((start, end)) = unique_line_span(source, old_text, |line| line.trim_end()) {
        let mut out = String::with_capacity(source.len() + new_text.len());
        out.push_str(source.get(..start).unwrap_or_default());
        out.push_str(new_text);
        out.push_str(source.get(end..).unwrap_or_default());
        return Ok(out);
    }
    if let Some((start, end)) = unique_line_span(source, old_text, str::trim) {
        let matched = source.get(start..end).unwrap_or_default();
        let adjusted = reindent_replacement(matched, old_text, new_text);
        let mut out = String::with_capacity(source.len() + adjusted.len());
        out.push_str(source.get(..start).unwrap_or_default());
        out.push_str(&adjusted);
        out.push_str(source.get(end..).unwrap_or_default());
        return Ok(out);
    }
    Err(invalid("old_text does not match the complete source"))
}

fn unique_line_span(
    source: &str,
    old_text: &str,
    normalize: impl Fn(&str) -> &str,
) -> Option<(usize, usize)> {
    let needle: Vec<&str> = old_text.lines().map(&normalize).collect();
    if needle.is_empty() {
        return None;
    }
    let lines = line_ranges(source);
    if needle.len() > lines.len() {
        return None;
    }
    let mut found: Option<(usize, usize)> = None;
    let last_start = lines.len() - needle.len();
    for start_idx in 0..=last_start {
        let mut matches = true;
        for (offset, expected) in needle.iter().enumerate() {
            let Some(&(line_start, content_end, _)) = lines.get(start_idx + offset) else {
                matches = false;
                break;
            };
            let candidate = source.get(line_start..content_end).unwrap_or_default();
            if normalize(candidate) != *expected {
                matches = false;
                break;
            }
        }
        if matches {
            if found.is_some() {
                return None;
            }
            let first = lines.get(start_idx)?;
            let last = lines.get(start_idx + needle.len() - 1)?;
            let span_end = if old_text.ends_with('\n') {
                last.2
            } else {
                last.1
            };
            found = Some((first.0, span_end));
        }
    }
    found
}

/// Return `(line_start, content_end_without_newline, line_end_with_newline)` for each line.
fn line_ranges(source: &str) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut pos = 0;
    for segment in source.split_inclusive('\n') {
        let end = pos + segment.len();
        let trimmed = segment
            .strip_suffix('\n')
            .map_or(segment, |s| s.strip_suffix('\r').unwrap_or(s));
        out.push((pos, pos + trimmed.len(), end));
        pos = end;
    }
    out
}

/// Shift `new_text` indentation to match the base indent of the uniquely matched block.
fn reindent_replacement(matched: &str, old_text: &str, new_text: &str) -> String {
    let src_indent = first_indent(matched);
    let old_indent = first_indent(old_text);
    if src_indent == old_indent {
        return new_text.to_owned();
    }
    let mut out = String::with_capacity(new_text.len() + 16);
    for segment in new_text.split_inclusive('\n') {
        let stripped = segment.strip_prefix(old_indent).unwrap_or(segment);
        if !stripped.trim().is_empty() {
            out.push_str(src_indent);
        }
        out.push_str(stripped);
    }
    out
}

fn first_indent(text: &str) -> &str {
    for line in text.lines() {
        if !line.trim().is_empty() {
            let ws = line.len() - line.trim_start().len();
            return line.get(..ws).unwrap_or_default();
        }
    }
    ""
}

#[cfg(test)]
mod fuzzy_tests {
    use super::*;

    #[test]
    fn unique_normalized_recovers_trailing_space_and_indent_drift() {
        let src = "fn main() {\n    let x = 1;  \n    println!(\"{x}\");\n}\n";
        let req = Request {
            path: "a.rs".into(),
            operation: Operation::Edit {
                old_text: "  let x = 1;\n  println!(\"{x}\");".into(),
                new_text: "  let x = 2;\n  println!(\"{x}\");".into(),
            },
            guard: None,
        };
        let out = req.content(Some(src)).expect("unique indent recovery");
        assert!(out.contains("    let x = 2;\n    println!(\"{x}\");"));
    }

    #[test]
    fn ambiguous_normalized_match_is_refused() {
        let src = "fn a() {\n    let x = 1;\n}\nfn b() {\n    let x = 1;\n}\n";
        let req = Request {
            path: "a.rs".into(),
            operation: Operation::Edit {
                old_text: "let x = 1;".into(),
                new_text: "let x = 2;".into(),
            },
            guard: None,
        };
        assert!(req.content(Some(src)).is_err());
    }
}
