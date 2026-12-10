//! Making sense of the JSON a model actually emitted. Models get two things wrong often enough to
//! repair rather than report: a raw control character inside a string — a literal newline in an
//! `edit` call's `content` — and an invalid backslash escape out of a regex or a Windows path.
//! Nothing here changes what the document says; anything still unparseable is reported.

/// The escapes JSON actually defines. A backslash before anything else was forgotten, not meant.
const ESCAPES: [char; 8] = ['"', '\\', '/', 'b', 'f', 'n', 'r', 't'];

/// Parse the arguments of a call, repairing common model formatting errors.
///
/// # Errors
/// When it still does not parse, with the message the model is shown.
pub fn arguments(raw: &str) -> Result<serde_json::Value, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(serde_json::json!({}));
    }
    if let Ok(value) = serde_json::from_str(text) {
        return Ok(value);
    }
    let unfenced = strip_code_fence(text);
    if let Ok(value) = serde_json::from_str(unfenced) {
        return Ok(value);
    }
    let mended = mend(unfenced);
    if let Ok(value) = serde_json::from_str(&mended) {
        return Ok(value);
    }
    let cleaned = repair_structure(&mended);
    if let Ok(value) = serde_json::from_str(&cleaned) {
        return Ok(value);
    }
    let quoted = mend(&single_to_double_quotes(unfenced));
    let quoted_cleaned = repair_structure(&quoted);
    serde_json::from_str(&quoted_cleaned).map_err(|why| {
        format!(
            "the arguments were not valid JSON: {why}. Send the call again with the arguments \
             as one JSON object, escaping any newline inside a string as \\n."
        )
    })
}

/// Remove an outer markdown code fence wrapping a JSON payload.
fn strip_code_fence(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("```") else {
        return text;
    };
    let Some(nl) = rest.find('\n') else {
        return text;
    };
    let header = rest.get(..nl).unwrap_or_default().trim();
    if !header.is_empty()
        && !header
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return text;
    }
    let body = rest.get(nl + 1..).unwrap_or_default().trim_end();
    body.strip_suffix("```").map_or(text, str::trim)
}

/// Remove trailing commas before closing delimiters and close unbalanced outer braces/brackets
/// when no string literal is left open.
fn repair_structure(text: &str) -> String {
    let without_commas = strip_trailing_commas(text);
    close_unbalanced(&without_commas)
}

/// Remove commas followed only by whitespace and `}` or `]` outside strings.
fn strip_trailing_commas(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    let mut escaped = false;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if inside {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                inside = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            inside = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == ',' {
            let mut j = i + 1;
            while chars.get(j).is_some_and(|ch| ch.is_whitespace()) {
                j += 1;
            }
            if matches!(chars.get(j), Some('}' | ']')) {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Append missing closing `}`/`]` tokens when all strings are closed and a value ended cleanly.
fn close_unbalanced(text: &str) -> String {
    let mut stack: Vec<char> = Vec::new();
    let mut inside = false;
    let mut escaped = false;
    let mut last_token: Option<char> = None;
    for c in text.chars() {
        if inside {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                inside = false;
                last_token = Some('"');
            }
            continue;
        }
        match c {
            '"' => inside = true,
            '{' => {
                stack.push('}');
                last_token = Some('{');
            }
            '[' => {
                stack.push(']');
                last_token = Some('[');
            }
            '}' | ']' => {
                if stack.last() == Some(&c) {
                    stack.pop();
                } else {
                    return text.to_owned();
                }
                last_token = Some(c);
            }
            ch if ch.is_whitespace() => {}
            ch => last_token = Some(ch),
        }
    }
    if inside || stack.is_empty() || stack.len() > 8 {
        return text.to_owned();
    }
    if matches!(last_token, Some(':' | ',')) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + stack.len());
    out.push_str(text);
    while let Some(closing) = stack.pop() {
        out.push(closing);
    }
    out
}

/// Convert single-quoted string literals outside double-quoted strings into JSON strings.
fn single_to_double_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut in_double = false;
    let mut in_single = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_double {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else if c == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            match c {
                '\\' => match chars.peek() {
                    Some('\'') => {
                        chars.next();
                        out.push('\'');
                    }
                    Some(_) => {
                        out.push('\\');
                        if let Some(next) = chars.next() {
                            out.push(next);
                        }
                    }
                    None => out.push('\\'),
                },
                '\'' => {
                    in_single = false;
                    out.push('"');
                }
                '"' => out.push_str("\\\""),
                other => out.push(other),
            }
            continue;
        }
        match c {
            '"' => {
                in_double = true;
                out.push('"');
            }
            '\'' => {
                in_single = true;
                out.push('"');
            }
            other => out.push(other),
        }
    }
    out
}

/// Escape what a model left raw inside a string. One pass, tracking whether the cursor is inside a
/// string literal; everything outside one is passed through untouched.
#[must_use]
pub fn mend(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut inside = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                inside = !inside;
                out.push(c);
            }
            // A backslash inside a string either starts an escape or is one the model forgot to
            // double. Outside a string it is left where it is.
            '\\' if inside => match chars.peek() {
                Some(next) if ESCAPES.contains(next) || *next == 'u' => {
                    out.push(c);
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                _ => out.push_str("\\\\"),
            },
            // A literal newline in a JSON string is invalid; escaped, it is the string the model meant.
            '\n' if inside => out.push_str("\\n"),
            '\r' if inside => out.push_str("\\r"),
            '\t' if inside => out.push_str("\\t"),
            other if inside && (other as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", other as u32));
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_json_is_left_exactly_as_it_was() {
        let value = arguments(r#"{"path":"a.rs","line":3}"#).expect("parses");
        assert_eq!(value["path"], "a.rs");
        assert_eq!(value["line"], 3);
    }

    #[test]
    fn a_raw_newline_inside_a_string_is_escaped() {
        // The common one: a model writing code into an `edit` call puts the newlines in raw.
        let value = arguments("{\"content\":\"one\ntwo\"}").expect("repaired");
        assert_eq!(
            value["content"], "one\ntwo",
            "and it is still the same string"
        );
    }

    #[test]
    fn a_tab_and_a_carriage_return_go_the_same_way() {
        let value = arguments("{\"a\":\"x\ty\",\"b\":\"p\rq\"}").expect("repaired");
        assert_eq!(value["a"], "x\ty");
        assert_eq!(value["b"], "p\rq");
    }

    #[test]
    fn a_backslash_that_is_not_an_escape_becomes_a_backslash() {
        // Out of a regex, and out of a Windows path. Both are plainly a literal backslash.
        let value = arguments(r#"{"pattern":"\d+","path":"C:\Users"}"#).expect("repaired");
        assert_eq!(value["pattern"], r"\d+");
        assert_eq!(value["path"], r"C:\Users");
    }

    #[test]
    fn a_real_escape_survives_the_repair() {
        // The repair must not double a backslash that was already doing its job.
        let value = arguments(r#"{"a":"one\ntwo","b":"say \"hi\"","c":"\u0041"}"#).expect("parses");
        assert_eq!(value["a"], "one\ntwo");
        assert_eq!(value["b"], "say \"hi\"");
        assert_eq!(value["c"], "A");
    }

    #[test]
    fn a_newline_between_fields_is_not_touched() {
        // Outside a string a newline is whitespace and already valid.
        let value = arguments("{\n  \"path\": \"a.rs\"\n}").expect("parses");
        assert_eq!(value["path"], "a.rs");
    }

    #[test]
    fn nothing_at_all_is_an_empty_object() {
        assert_eq!(arguments("").expect("empty"), serde_json::json!({}));
        assert_eq!(arguments("   ").expect("blank"), serde_json::json!({}));
    }

    #[test]
    fn something_beyond_repair_says_so_rather_than_becoming_nothing() {
        // A truncated turn produces this and nothing can be done about it. Saying so is the point:
        // the model was handed `null` before, which reads as "you asked for nothing".
        let why = arguments(r#"{"path": "a.rs"#).expect_err("truncated");
        assert!(why.contains("not valid JSON"), "{why}");
        assert!(why.contains("JSON object"), "and says what to do: {why}");
    }

    #[test]
    fn a_repair_never_changes_what_the_document_says() {
        // The rule that makes this safe. Every character out is the character in, or its escape.
        for (given, key, meant) in [
            ("{\"a\":\"x\ny\"}", "a", "x\ny"),
            (r#"{"a":"x\qy"}"#, "a", r"x\qy"),
            ("{\"a\":\"x\u{7}y\"}", "a", "x\u{7}y"),
        ] {
            assert_eq!(arguments(given).expect("repaired")[key], meant, "{given}");
        }
    }

    #[test]
    fn strips_markdown_code_fences_wrapping_arguments() {
        let value = arguments("```json\n{\"path\":\"src/lib.rs\"}\n```").expect("unfenced");
        assert_eq!(value["path"], "src/lib.rs");

        let bare = arguments("```\n{\"a\": 1,}\n```").expect("bare fence + trailing comma");
        assert_eq!(bare["a"], 1);
    }

    #[test]
    fn strips_trailing_commas_outside_strings() {
        let value =
            arguments(r#"{"path":"a, }","items":[1, 2, ],"ok":true,}"#).expect("repaired commas");
        assert_eq!(value["path"], "a, }");
        assert_eq!(value["items"], serde_json::json!([1, 2]));
        assert_eq!(value["ok"], true);
    }

    #[test]
    fn closes_missing_outer_braces_only_when_strings_are_complete() {
        let closed = arguments(r#"{"path":"a.rs","nested":[1,2"#).expect("closed");
        assert_eq!(closed["path"], "a.rs");
        assert_eq!(closed["nested"], serde_json::json!([1, 2]));

        assert!(arguments(r#"{"path": "a.rs"#).is_err());
        assert!(arguments(r#"{"path":"#).is_err());
    }

    #[test]
    fn repairs_single_quoted_json_keys_and_values() {
        let value = arguments("{'path': 'src/main.rs', 'note': 'say \"hi\"'}").expect("single");
        assert_eq!(value["path"], "src/main.rs");
        assert_eq!(value["note"], "say \"hi\"");
    }
}
