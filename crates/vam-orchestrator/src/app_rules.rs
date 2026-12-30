//! The company's rules for apps: one text that an admin saves beside the org theme
//! (full-apps FA-R200 to FA-R203). It is never part of the theme that pages are drawn with.

use crate::error::OrchestratorError;

/// The most the rules may be, in bytes of UTF-8, once tidied.
pub const MAX_BYTES: usize = 4096;

/// The text as it is kept: line ends as `\n` and no white space at either end. `""` removes the
/// rules. A refusal names `appRules` and never holds the text.
pub(crate) fn tidy(raw: &serde_json::Value) -> Result<String, OrchestratorError> {
    let refused = |why: String| OrchestratorError::InvalidContract(format!("`appRules` {why}"));
    let Some(raw) = raw.as_str() else {
        return Err(refused("must be text".into()));
    };
    let text = raw.replace("\r\n", "\n").replace(
        ['\r', '\u{B}', '\u{C}', '\u{85}', '\u{2028}', '\u{2029}'],
        "\n",
    );
    let text = text.trim();
    if text.len() > MAX_BYTES {
        return Err(refused(format!(
            "has {} bytes; at most {} fit",
            grouped(text.len()),
            grouped(MAX_BYTES)
        )));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(refused("holds a control character".into()));
    }
    Ok(text.to_string())
}

/// `4097` as `4,097`.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    fn refusal(raw: Value) -> String {
        match tidy(&raw) {
            Err(OrchestratorError::InvalidContract(message)) => message,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn every_line_end_becomes_one_newline() {
        for end in [
            "\r\n", "\r", "\n", "\u{B}", "\u{C}", "\u{85}", "\u{2028}", "\u{2029}",
        ] {
            assert_eq!(tidy(&json!(format!("a{end}b"))).unwrap(), "a\nb", "{end:?}");
        }
        assert_eq!(tidy(&json!("a\r\n\r\nb")).unwrap(), "a\n\nb");
    }

    #[test]
    fn white_space_at_both_ends_goes_and_an_empty_text_stays_empty() {
        assert_eq!(tidy(&json!("\r\n\n  a\tb \u{85}\n")).unwrap(), "a\tb");
        for empty in ["", "   ", "\r\n\t\u{2028}"] {
            assert_eq!(tidy(&json!(empty)).unwrap(), "", "{empty:?}");
        }
    }

    #[test]
    fn what_is_no_text_is_refused() {
        for raw in [json!(null), json!(5), json!(true), json!(["a"]), json!({})] {
            assert_eq!(refusal(raw), "`appRules` must be text");
        }
    }

    #[test]
    fn the_limit_counts_bytes_of_the_tidied_text() {
        let full = "a".repeat(MAX_BYTES);
        assert_eq!(tidy(&json!(full)).unwrap(), full);
        assert_eq!(tidy(&json!(format!("  {full}\r\n"))).unwrap(), full);
        assert_eq!(
            refusal(json!("a".repeat(MAX_BYTES + 1))),
            "`appRules` has 4,097 bytes; at most 4,096 fit"
        );
        // Letters of 3 bytes: 1,365 of them and one of 1 byte fit, one more byte does not.
        let euros = format!("{}a", "€".repeat(1365));
        assert_eq!(euros.len(), MAX_BYTES);
        assert_eq!(tidy(&json!(euros)).unwrap(), euros);
        assert!(refusal(json!(format!("{euros}a"))).contains("4,097 bytes"));
        // `\r\n` counts as the one byte it becomes.
        let lines = "a\r\n".repeat(MAX_BYTES / 2 - 1) + "a";
        assert!(tidy(&json!(lines)).is_ok());
    }

    #[test]
    fn a_control_character_is_refused_and_the_text_is_not_said() {
        for c in ['\0', '\u{1}', '\u{1B}', '\u{7F}', '\u{9F}'] {
            assert_eq!(
                refusal(json!(format!("secret{c}text"))),
                "`appRules` holds a control character",
                "{c:?}"
            );
        }
    }
}
