//! The rules file (MB-R3, MB-R19): compiled defaults when absent, otherwise the file alone,
//! replacing the defaults whole. A bad file is an error, never a fallback.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{MemoryError, ToolError};
use crate::gate::ScopeKind;

/// A saved fact is at most this many characters (MB-R8). Locked: no rules file changes it.
pub const MAX_TEXT_CHARS: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MaxFacts {
    pub personal: u32,
    pub space: u32,
    pub pinned: u32,
    /// The cap of the About you list (ME-R301); 0 turns the list off. The key is optional.
    pub about_you: u32,
}

/// `max_facts.about_you` when a file has no key, and in the defaults.
const ABOUT_YOU_DEFAULT: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rules {
    pub version: u32,
    pub must: Vec<String>,
    pub may: Vec<String>,
    pub must_not: Vec<String>,
    pub space_memory: bool,
    pub shared_app_memory: bool,
    pub retention_days_unused: u32,
    pub max_facts: MaxFacts,
    /// Keep the person's own messages as episodes (MEI-R8). The key is optional in a file.
    pub episode_memory: bool,
}

impl Default for Rules {
    /// The VAM defaults (design-personal section 5).
    fn default() -> Self {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect();
        Self {
            version: 1,
            must: words(&["Save only what the person said or corrected in this conversation."]),
            may: words(&["preference", "correction", "current_work", "contact_style"]),
            must_not: words(&["health", "money", "other_people_private", "government_id"]),
            space_memory: true,
            shared_app_memory: false,
            retention_days_unused: 90,
            max_facts: MaxFacts {
                personal: 200,
                space: 200,
                pinned: 10,
                about_you: ABOUT_YOU_DEFAULT,
            },
            episode_memory: true,
        }
    }
}

// The file shape: every key required, none unknown. Numbers are read wide so that an out of range
// value is reported with its line instead of a type error.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRules {
    version: i64,
    must: Vec<String>,
    may: Vec<String>,
    must_not: Vec<String>,
    space_memory: bool,
    shared_app_memory: bool,
    retention_days_unused: i64,
    max_facts: RawMax,
    // The one optional key: a file written before M8 has none (MEI-R8).
    #[serde(default)]
    episode_memory: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMax {
    personal: i64,
    space: i64,
    pinned: i64,
    #[serde(default)]
    about_you: Option<i64>,
}

impl Rules {
    /// MB-R8: the rules gate of a save, after the locked gate and the secret check. `text` is the
    /// trimmed text. Answers `memory_refused:` naming the rule.
    pub fn check_save(
        &self,
        text: &str,
        category: &str,
        scope: ScopeKind,
    ) -> Result<(), ToolError> {
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(ToolError::refused(&format!(
                "text is over {MAX_TEXT_CHARS} characters (locked rule)"
            )));
        }
        if self.must_not.iter().any(|c| c == category) {
            return Err(ToolError::refused(&format!("must_not: {category}")));
        }
        if !self.may.iter().any(|c| c == category) {
            return Err(ToolError::refused(&format!(
                "may: category `{category}` is not one of the allowed categories"
            )));
        }
        if scope == ScopeKind::Space && !self.space_memory {
            return Err(ToolError::refused("space_memory is false: no Space facts"));
        }
        if scope == ScopeKind::AboutYou && !self.about_you_on() {
            return Err(ToolError::refused(
                "max_facts.about_you is 0: About you is off",
            ));
        }
        Ok(())
    }

    /// Whether the About you list is offered, compared, searched and briefed (ME-R301).
    pub fn about_you_on(&self) -> bool {
        self.max_facts.about_you > 0
    }

    /// Load the rules: `None` or a missing file gives the defaults; anything else is the file alone.
    pub fn load(path: Option<&Path>) -> Result<Self, MemoryError> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(path, &text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(MemoryError::io(path, e)),
        }
    }

    /// Parse and validate a rules file's text (`path` is only named in errors).
    pub fn parse(path: &Path, text: &str) -> Result<Self, MemoryError> {
        let fail = |line: usize, message: String| MemoryError::Rules {
            file: path.to_path_buf(),
            line,
            message,
        };
        let raw: RawRules = serde_yaml::from_str(text).map_err(|e| {
            let line = e.location().map(|l| l.line()).unwrap_or(1);
            fail(line, e.to_string())
        })?;
        let key_line = |key: &str| {
            text.lines()
                .position(|l| {
                    let pat = format!("{key}:");
                    l.match_indices(&pat).any(|(i, _)| {
                        l[..i]
                            .chars()
                            .last()
                            .is_none_or(|c| c.is_whitespace() || c == '{' || c == ',')
                    })
                })
                .map_or(1, |i| i + 1)
        };
        let range = |key: &str, v: i64, lo: i64, hi: i64| -> Result<u32, MemoryError> {
            if (lo..=hi).contains(&v) {
                Ok(v as u32)
            } else {
                Err(fail(
                    key_line(key),
                    format!("{key} must be {lo} to {hi}, found {v}"),
                ))
            }
        };
        if raw.version != 1 {
            return Err(fail(
                key_line("version"),
                format!("version must be 1, found {}", raw.version),
            ));
        }
        Ok(Self {
            version: 1,
            must: raw.must,
            may: raw.may,
            must_not: raw.must_not,
            space_memory: raw.space_memory,
            shared_app_memory: raw.shared_app_memory,
            retention_days_unused: range(
                "retention_days_unused",
                raw.retention_days_unused,
                1,
                3650,
            )?,
            max_facts: MaxFacts {
                personal: range("personal", raw.max_facts.personal, 1, 10000)?,
                space: range("space", raw.max_facts.space, 1, 10000)?,
                pinned: range("pinned", raw.max_facts.pinned, 1, 10000)?,
                about_you: match raw.max_facts.about_you {
                    Some(v) => range("about_you", v, 0, 10000)?,
                    None => ABOUT_YOU_DEFAULT,
                },
            },
            episode_memory: raw.episode_memory.unwrap_or(true),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = "version: 1\nmust: [\"only what was said\"]\nmay: [preference]\nmust_not: [health]\nspace_memory: false\nshared_app_memory: true\nretention_days_unused: 30\nmax_facts: { personal: 5, space: 6, pinned: 2 }\n";

    fn msg(r: Result<(), ToolError>) -> String {
        r.unwrap_err().message
    }

    #[test]
    fn text_over_300_chars_is_refused() {
        let rules = Rules::default();
        let ok = "é".repeat(300);
        assert!(rules
            .check_save(&ok, "preference", ScopeKind::Personal)
            .is_ok());
        // Chars, not bytes: 301 two-byte chars is over, 300 is not.
        let over = "é".repeat(301);
        let m = msg(rules.check_save(&over, "preference", ScopeKind::Personal));
        assert!(m.starts_with("memory_refused: text is over 300"), "{m}");
        // The limit is locked: a rules file has no key for it, and it still applies when the
        // category would be refused too (the length is named first).
        let m = msg(rules.check_save(&over, "health", ScopeKind::Personal));
        assert!(m.contains("over 300"), "{m}");
    }

    #[test]
    fn categories_follow_may_and_must_not() {
        let rules = Rules::default();
        for c in ["preference", "correction", "current_work", "contact_style"] {
            assert!(rules.check_save("x", c, ScopeKind::Personal).is_ok(), "{c}");
        }
        assert_eq!(
            msg(rules.check_save("x", "health", ScopeKind::Personal)),
            "memory_refused: must_not: health"
        );
        let m = msg(rules.check_save("x", "fact", ScopeKind::Personal));
        assert!(m.starts_with("memory_refused: may:"), "{m}");
        // A category in both lists is named by must_not.
        let both = Rules {
            may: vec!["health".into()],
            must_not: vec!["health".into()],
            ..Rules::default()
        };
        assert_eq!(
            msg(both.check_save("x", "health", ScopeKind::Personal)),
            "memory_refused: must_not: health"
        );
        // Categories are exact: no case folding.
        assert!(rules
            .check_save("x", "Preference", ScopeKind::Personal)
            .is_err());
    }

    #[test]
    fn space_scope_follows_space_memory() {
        let mut rules = Rules::default();
        assert!(rules
            .check_save("x", "preference", ScopeKind::Space)
            .is_ok());
        rules.space_memory = false;
        let m = msg(rules.check_save("x", "preference", ScopeKind::Space));
        assert!(m.starts_with("memory_refused: space_memory"), "{m}");
        assert!(rules
            .check_save("x", "preference", ScopeKind::Personal)
            .is_ok());
    }

    #[test]
    fn episode_memory_defaults_to_on() {
        assert!(Rules::default().episode_memory);
        assert!(Rules::load(None).unwrap().episode_memory);
        let r = Rules::parse(
            Path::new("r.yaml"),
            &format!("{FULL}episode_memory: false\n"),
        )
        .unwrap();
        assert!(!r.episode_memory);
    }

    #[test]
    fn an_older_file_without_the_key_still_loads() {
        let r = Rules::parse(Path::new("r.yaml"), FULL).unwrap();
        assert!(r.episode_memory);
        let good = include_str!("../tests/good-rules.yaml");
        assert!(
            Rules::parse(Path::new("good.yaml"), good)
                .unwrap()
                .episode_memory
        );
    }

    #[test]
    fn episode_memory_must_be_a_boolean() {
        for bad in ["\"yes please\"", "3", "[true]", "{a: 1}"] {
            let text = format!("{FULL}episode_memory: {bad}\n");
            assert_eq!(line_of(&text), 9, "{bad}");
        }
    }

    fn line_of(text: &str) -> usize {
        match Rules::parse(Path::new("r.yaml"), text) {
            Err(MemoryError::Rules { line, .. }) => line,
            other => panic!("expected a rules error, got {other:?}"),
        }
    }

    #[test]
    fn absent_file_uses_the_defaults() {
        let t = tempfile::tempdir().unwrap();
        let d = Rules::load(Some(&t.path().join("none.yaml"))).unwrap();
        assert_eq!(d, Rules::load(None).unwrap());
        assert_eq!(d.retention_days_unused, 90);
        assert_eq!(
            (d.max_facts.personal, d.max_facts.space, d.max_facts.pinned),
            (200, 200, 10)
        );
        assert!(d.space_memory && !d.shared_app_memory);
    }

    #[test]
    fn a_file_replaces_the_defaults_whole() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("rules.yaml");
        std::fs::write(&p, FULL).unwrap();
        let r = Rules::load(Some(&p)).unwrap();
        assert_eq!(r.retention_days_unused, 30);
        assert_eq!(r.max_facts.personal, 5);
        assert_eq!(r.may, vec!["preference".to_string()]);
        assert_eq!(r.must_not, vec!["health".to_string()]);
        assert!(!r.space_memory && r.shared_app_memory);
        assert_ne!(r, Rules::default());
    }

    #[test]
    fn bad_files_are_refused_with_the_line() {
        // A syntax error names its line.
        assert_eq!(line_of("version: 1\nmust: [unclosed\nmay: []\n"), 3);
        // An unknown key names its line.
        let unknown = FULL.replace("space_memory", "space_memry");
        assert_eq!(line_of(&unknown), 5);
        // A missing key is refused.
        let missing = FULL.replace("shared_app_memory: true\n", "");
        assert!(Rules::parse(Path::new("r.yaml"), &missing).is_err());
        // Out of range values and a wrong version name their key's line.
        assert_eq!(line_of(&FULL.replace("version: 1", "version: 2")), 1);
        assert_eq!(
            line_of(&FULL.replace("retention_days_unused: 30", "retention_days_unused: 0")),
            7
        );
        assert_eq!(
            line_of(&FULL.replace("retention_days_unused: 30", "retention_days_unused: 3651")),
            7
        );
        assert_eq!(line_of(&FULL.replace("personal: 5", "personal: 0")), 8);
        assert_eq!(line_of(&FULL.replace("space: 6", "space: 10001")), 8);
        // An empty file misses every key; the error shows file and line.
        let err = Rules::parse(Path::new("/etc/r.yaml"), "").unwrap_err();
        assert!(err.to_string().starts_with("/etc/r.yaml:"), "{err}");
        // A file that does not parse never falls back to the defaults through `load`.
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("rules.yaml");
        std::fs::write(&p, "version: 1\n").unwrap();
        assert!(Rules::load(Some(&p)).is_err());
    }

    fn with_max(max: &str) -> Result<Rules, MemoryError> {
        let text = FULL.replace("pinned: 2", &format!("pinned: 2{max}"));
        Rules::parse(Path::new("r.yaml"), &text)
    }

    #[test]
    fn about_you_defaults_to_100() {
        assert_eq!(Rules::default().max_facts.about_you, 100);
        // A file of an earlier version has no key.
        assert_eq!(with_max("").unwrap().max_facts.about_you, 100);
        assert_eq!(with_max(", about_you: 7").unwrap().max_facts.about_you, 7);
    }

    #[test]
    fn about_you_takes_zero_and_the_others_do_not() {
        let off = with_max(", about_you: 0").unwrap();
        assert!(!off.about_you_on());
        assert!(with_max(", about_you: 10000").unwrap().about_you_on());
        for bad in ["-1", "10001"] {
            let e = with_max(&format!(", about_you: {bad}")).unwrap_err();
            assert!(e.to_string().contains("about_you"), "{e}");
        }
        for (from, to) in [
            ("personal: 5", "personal: 0"),
            ("space: 6", "space: 0"),
            ("pinned: 2", "pinned: 0"),
        ] {
            let text = FULL.replace(from, to);
            assert!(Rules::parse(Path::new("r.yaml"), &text).is_err(), "{to}");
        }
    }
}
