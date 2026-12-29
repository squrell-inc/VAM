//! The locked gate (MB-R6, MB-R7, MB-R15): checks no rules file can loosen. Every scope key comes
//! from the host-stamped `CallerContext`, never from a call's arguments.

use vam_spec::v1::CallerContext;

use crate::error::ToolError;
use crate::rules::Rules;
use crate::store::{valid_tenant, Scope};

/// The host-stamped caller, copied out of the `CallerContext`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Caller {
    pub tenant: String,
    pub user: String,
    pub agent: String,
    pub space: String,
    pub thread: String,
    /// Empty for a person; `broker:<id>` for a triggered run.
    pub run_source: String,
    /// Empty for a personal run; the shared App's id otherwise.
    pub app_id: String,
}

impl Caller {
    /// A missing context is a caller with nothing stamped: every gate refuses it.
    pub fn from_context(ctx: Option<&CallerContext>) -> Self {
        let Some(c) = ctx else {
            return Self::default();
        };
        Self {
            tenant: c.tenant_id.clone(),
            user: c.user_id.clone(),
            agent: c.agent_urn.clone(),
            space: c.space_id.clone(),
            thread: c.thread_id.clone(),
            run_source: c.run_source.clone(),
            app_id: c.app_id.clone(),
        }
    }

    fn personal_scope(&self) -> Option<Scope> {
        (!self.user.is_empty() && !self.agent.is_empty()).then(|| Scope::Personal {
            user_id: self.user.clone(),
            agent_urn: self.agent.clone(),
        })
    }

    fn space_scope(&self) -> Option<Scope> {
        (!self.space.is_empty()).then(|| Scope::Space {
            space_id: self.space.clone(),
        })
    }
}

impl Caller {
    fn about_you_scope(&self) -> Option<Scope> {
        (!self.user.is_empty() && !self.agent.is_empty()).then(|| Scope::AboutYou {
            user_id: self.user.clone(),
            agent_urn: self.agent.clone(),
        })
    }
}

/// The scope an action names: only `personal`, `about_you` or `space`, never an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    Personal,
    Space,
    AboutYou,
}

impl ScopeKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "personal" => Some(Self::Personal),
            "space" => Some(Self::Space),
            "about_you" => Some(Self::AboutYou),
            _ => None,
        }
    }
}

/// The checks that need no arguments. `needs_person` is true for `remember`: a run with a
/// `run_source` has no person present and may not write. Reading (`recall`) needs no person.
pub fn locked_gate(caller: &Caller, rules: &Rules, needs_person: bool) -> Result<(), ToolError> {
    if needs_person && !caller.run_source.is_empty() {
        return Err(ToolError::scope_refused(
            "no person is present in this run (locked rule)",
        ));
    }
    if caller.tenant.is_empty() || !valid_tenant(&caller.tenant) {
        return Err(ToolError::scope_refused("the caller has no valid tenant"));
    }
    if !caller.app_id.is_empty() && !rules.shared_app_memory {
        return Err(ToolError::scope_refused(
            "memory is off in a shared app (shared_app_memory is false)",
        ));
    }
    Ok(())
}

/// The scope key an action reaches, or the refusal: personal memory is never reachable from a
/// shared app, and a scope whose ids are not stamped is refused.
pub fn scope_for(caller: &Caller, kind: ScopeKind) -> Result<Scope, ToolError> {
    match kind {
        ScopeKind::Personal => {
            if !caller.app_id.is_empty() {
                return Err(ToolError::scope_refused(
                    "personal memory is not available in a shared app (locked rule)",
                ));
            }
            caller.personal_scope().ok_or_else(|| {
                ToolError::scope_refused("personal memory needs the user and the agent")
            })
        }
        ScopeKind::Space => caller
            .space_scope()
            .ok_or_else(|| ToolError::scope_refused("space memory needs a Space")),
        // ME-R300: the person's own list, so no shared app, and the agent must be stamped too.
        ScopeKind::AboutYou => {
            if !caller.app_id.is_empty() {
                return Err(ToolError::scope_refused(
                    "About you is not available in a shared app (locked rule)",
                ));
            }
            caller
                .about_you_scope()
                .ok_or_else(|| ToolError::scope_refused("About you needs the user and the agent"))
        }
    }
}

/// The scopes an id-based action (forget, pin, unpin) may find its fact in: the caller's own
/// personal scope and About you list (when it has the ids) and the caller's Space. The first two
/// are `lookup only` in a shared app, where they can only turn an answer into a refusal.
pub struct Candidates {
    pub personal: Option<Scope>,
    pub space: Option<Scope>,
    pub about_you: Option<Scope>,
}

pub fn candidates(caller: &Caller) -> Result<Candidates, ToolError> {
    let c = Candidates {
        personal: caller.personal_scope(),
        space: caller.space_scope(),
        about_you: caller.about_you_scope(),
    };
    if c.personal.is_none() && c.space.is_none() {
        return Err(ToolError::scope_refused(
            "the caller has neither a user and agent nor a Space",
        ));
    }
    Ok(c)
}

/// MB-R7: secret-shaped text is never saved. The whole text (PEM blocks) and every
/// whitespace-split word with surrounding punctuation trimmed are checked.
pub fn refuse_secret(text: &str) -> Result<(), ToolError> {
    if secret_shaped(text) {
        Err(ToolError::refused("no secrets (locked rule)"))
    } else {
        Ok(())
    }
}

/// [`refuse_secret`], plus a password written in plain words (ME-R405), for what a person typed.
pub fn refuse_secret_in_words(text: &str) -> Result<(), ToolError> {
    refuse_secret(text)?;
    if password_in_words(text) {
        Err(ToolError::refused("no secrets (locked rule)"))
    } else {
        Ok(())
    }
}

/// The words for a password; `api` also needs `key`, with at most `_`, `-` or spaces between.
const PASSWORD_WORDS: &[&str] = &[
    "password",
    "passcode",
    "passphrase",
    "passwort",
    "pwd",
    "api",
];
/// The shortest value after `:` or `=`, and after `is` or `ist`.
const MIN_AFTER_COLON: usize = 4;
const MIN_AFTER_IS: usize = 6;
/// Quotes that may stand between the word, the `:` or `=`, and the value.
const CLOSING_QUOTES: &[char] = &[
    '"', '\'', '`', '\u{201c}', '\u{201d}', '\u{2018}', '\u{2019}',
];

/// A quote or a `*`, as JSON and Markdown put around a word.
fn is_wrapping(c: char) -> bool {
    c == '*' || CLOSING_QUOTES.contains(&c)
}

/// A word for a password with a value behind it: `password: x`, or `password is x` where the value
/// holds a digit or a symbol.
fn password_in_words(text: &str) -> bool {
    let text = text.to_lowercase();
    PASSWORD_WORDS.iter().any(|word| {
        text.match_indices(word).any(|(at, _)| {
            if text[..at].ends_with(char::is_alphanumeric) {
                return false;
            }
            let mut rest = &text[at + word.len()..];
            if *word == "api" {
                let key = rest
                    .strip_prefix(['_', '-'])
                    .unwrap_or_else(|| rest.trim_start());
                match key.strip_prefix("key") {
                    Some(after) => rest = after,
                    None => return false,
                }
            }
            !rest.starts_with(char::is_alphanumeric) && value_follows(rest)
        })
    })
}

/// Whether `rest`, the text behind the word, gives a value.
fn value_follows(rest: &str) -> bool {
    let marks = [':', '='];
    let mut rest = rest.trim_start_matches(|c: char| c.is_whitespace() || is_wrapping(c));
    let mut colon = rest.starts_with(marks);
    if !colon {
        let Some(after) = rest.strip_prefix("ist").or_else(|| rest.strip_prefix("is")) else {
            return false;
        };
        if after.starts_with(char::is_alphanumeric) {
            return false;
        }
        rest = after.trim_start();
        colon = rest.starts_with(marks);
    }
    if colon {
        rest = rest.trim_start_matches(marks);
    }
    let value = rest
        .split_whitespace()
        // A lone `**` or quote is not the value; an empty pair of quotes is.
        .find(|w| {
            !w.chars().all(is_wrapping)
                || w.chars().filter(|c| CLOSING_QUOTES.contains(c)).count() > 1
        })
        .unwrap_or_default()
        .trim_start_matches([
            '"', '\'', '\u{201c}', '\u{201e}', '\u{2018}', '(', '[', '{', '<', '`', '*',
        ])
        .trim_end_matches([
            '.', '!', '?', '\u{2026}', ',', ';', ':', '"', '\'', '\u{201d}', '\u{201c}',
            '\u{2019}', ')', ']', '}', '>', '`', '*',
        ]);
    let length = value.chars().count();
    if colon {
        length >= MIN_AFTER_COLON
    } else {
        length >= MIN_AFTER_IS
            && value
                .chars()
                .any(|c| c.is_numeric() || !c.is_alphanumeric())
    }
}

fn secret_shaped(text: &str) -> bool {
    use vam_spec::vamfile_lite::looks_like_secret;
    let trimmed = text.trim();
    if looks_like_secret(trimmed) {
        return true;
    }
    // A word glued to a label (`key=sk-...`, `token:ghp_...`) is checked on its own too: the
    // locked rule would otherwise be dodged by leaving out the space.
    let is_edge = |c: char| !c.is_alphanumeric();
    let is_glue = |c: char| {
        matches!(
            c,
            '=' | ':' | ',' | ';' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'
        )
    };
    trimmed.split_whitespace().any(|word| {
        let hit = |w: &str| looks_like_secret(w) || looks_like_secret(w.trim_matches(is_edge));
        hit(word) || word.split(is_glue).any(hit)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::*;
    use serde_json::json;

    fn save(args: serde_json::Value, caller: &Caller, rules: &Rules) -> Result<String, ToolError> {
        let t = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::tests_support::store(t.path());
        crate::remember::remember(&store, rules, &call(caller, &args, "run1", ""))
    }

    fn pref(scope: &str) -> serde_json::Value {
        json!({"text": "Reply in German", "category": "preference", "scope": scope})
    }

    #[test]
    fn a_password_in_plain_words_is_a_secret() {
        for text in [
            "password: sunflower",
            "my password is hunter2",
            "Mein Passwort ist geheim1!",
            "WLAN-Passwort: Sonne",
            "Passwort ist Sonne1",
            "api key = abcd",
            "API Key is x9-42-ab",
            "pwd=1234",
            "DB_PASSWORD=sunflower",
            "My password is hunter2.",
            "password:\"qwer\"",
            "password:\nsunflower",
            "passcode is: abcd",
            "my passphrase ist = abcd",
            "a password policy, and then password: sunflower",
            "api_key=abcd",
            "API-KEY: abcd",
            "MY_APIKEY=abcd",
            "apiKey: \"abcd\"",
            "\"password\": \"hunter22\"",
            "{'api_key': 'abcd'}",
            "**Password:** hunter2",
            "**Password**: **hunter2**",
            "`password` = sunflower",
            "**Passwort** ist geheim1",
        ] {
            let e = refuse_secret_in_words(text).unwrap_err();
            assert_eq!(
                e.message, "memory_refused: no secrets (locked rule)",
                "{text}"
            );
        }
    }

    #[test]
    fn talk_about_passwords_is_not() {
        for text in [
            "my password is wrong",
            "where is the password policy",
            "Mein Passwort ist abgelaufen",
            "Passwort ist Sonn1",
            "api key: abc",
            "password is wrong!",
            "password is sunflower.",
            "password is isn't",
            "passwords: abcdef",
            "mypassword: abcdef",
            "password isabella123",
            "apikey is missing",
            "api__key: abcd",
            "**Password:** abc",
            "\"password\": \"\",",
            "password: \"\"\nusername",
        ] {
            assert!(refuse_secret_in_words(text).is_ok(), "{text}");
        }
    }

    #[test]
    fn no_save_with_no_person_present() {
        let mut c = person("u1", "a1", "sp1");
        c.run_source = "broker:vam.schedule".into();
        for scope in ["personal", "space"] {
            let e = save(pref(scope), &c, &Rules::default()).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        }
        // Forget, pin and unpin are writes too.
        for args in [
            json!({"forget": "f_1"}),
            json!({"pin": "f_1"}),
            json!({"unpin": "f_1"}),
        ] {
            let e = save(args, &c, &Rules::default()).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        }
        // The same call with a person present saves.
        let ok = save(
            pref("personal"),
            &person("u1", "a1", "sp1"),
            &Rules::default(),
        )
        .unwrap();
        assert!(ok.starts_with("Remembered f_"), "{ok}");
    }

    #[test]
    fn remember_refused_in_background_run() {
        let mut c = person("u1", "a1", "sp1");
        c.run_source = "background:bg_1".into();
        for scope in ["personal", "space"] {
            let e = save(pref(scope), &c, &Rules::default()).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        }
    }

    #[test]
    fn personal_is_refused_in_a_shared_app() {
        let t = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::tests_support::store(t.path());
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        // A personal fact saved from a personal run.
        let own = person("u1", "a1", "sp1");
        let saved =
            crate::remember::remember(&store, &rules, &call(&own, &pref("personal"), "r", ""))
                .unwrap();
        let id = saved.split_whitespace().nth(1).unwrap().to_string();
        // The same person in a shared app: personal save and every action on the personal fact
        // are refused, whatever the rules file says.
        let mut app = own.clone();
        app.app_id = "app_1".into();
        let e = crate::remember::remember(&store, &rules, &call(&app, &pref("personal"), "r", ""))
            .unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        for args in [
            json!({"forget": id}),
            json!({"pin": id}),
            json!({"unpin": id}),
        ] {
            let e =
                crate::remember::remember(&store, &rules, &call(&app, &args, "r", "")).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        }
        // Nothing changed.
        let f = store.get("acme", &id).unwrap().unwrap();
        assert!(f.retired_at.is_none() && !f.pinned);
    }

    #[test]
    fn space_in_a_shared_app_follows_the_rules_file() {
        let mut app = person("u1", "a1", "sp1");
        app.app_id = "app_1".into();
        // shared_app_memory false (the default): refused.
        let e = save(pref("space"), &app, &Rules::default()).unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        // true: a Space fact saves.
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        let ok = save(pref("space"), &app, &rules).unwrap();
        assert!(ok.starts_with("Remembered f_"), "{ok}");
    }

    #[test]
    fn missing_scope_ids_are_refused() {
        let rules = Rules::default();
        // No tenant.
        let mut c = person("u1", "a1", "sp1");
        c.tenant.clear();
        for scope in ["personal", "space"] {
            let e = save(pref(scope), &c, &rules).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        }
        // No user, no agent: personal refused, space fine.
        for (user, agent) in [("", "a1"), ("u1", "")] {
            let c = person(user, agent, "sp1");
            let e = save(pref("personal"), &c, &rules).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
            assert!(save(pref("space"), &c, &rules).is_ok());
        }
        // No Space: space refused, personal fine.
        let c = person("u1", "a1", "");
        let e = save(pref("space"), &c, &rules).unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        assert!(save(pref("personal"), &c, &rules).is_ok());
        // No context at all: refused, and id actions with no scope ids are refused too.
        let none = Caller::from_context(None);
        let e = save(pref("personal"), &none, &rules).unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        let bare = person("", "", "");
        let e = save(json!({"forget": "f_1"}), &bare, &rules).unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        // A tenant that is not a safe file name is refused.
        let mut c = person("u1", "a1", "sp1");
        c.tenant = "../x".into();
        let e = save(pref("personal"), &c, &rules).unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
    }

    #[test]
    fn secret_shaped_text_is_refused() {
        let rules = Rules::default();
        let c = person("u1", "a1", "sp1");
        let key = "sk-live1234567890abcdefghij";
        let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEow\n-----END RSA PRIVATE KEY-----";
        for text in [
            format!("My key is {key}"),
            format!("My key is \"{key}\"."),
            format!("({key}),"),
            format!("key={key}"),
            "token ghp_abcdefghijklmnopqrstuvwxyz0123456789".to_string(),
            "aws AKIAABCDEFGHIJKLMNOP!".to_string(),
            "slack xoxb-123-456".to_string(),
            pem.to_string(),
        ] {
            let args = json!({"text": text, "category": "fact", "scope": "personal"});
            let e = save(args, &c, &rules).unwrap_err();
            assert_eq!(
                e.message, "memory_refused: no secrets (locked rule)",
                "{text}"
            );
        }
        // Nothing was stored, and ordinary text with a short `sk-` word still saves.
        let t = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::tests_support::store(t.path());
        let args = json!({"text": format!("My key is {key}"), "category": "preference", "scope": "personal"});
        assert!(crate::remember::remember(&store, &rules, &call(&c, &args, "r", "")).is_err());
        assert!(store.events("acme").unwrap().is_empty());
        let args =
            json!({"text": "I like the sk-8 shoes", "category": "preference", "scope": "personal"});
        assert!(crate::remember::remember(&store, &rules, &call(&c, &args, "r", "")).is_ok());
    }

    fn about_you(user: &str, agent: &str) -> Scope {
        scope_for(&person(user, agent, "sp1"), ScopeKind::AboutYou).unwrap()
    }

    #[test]
    fn about_you_has_no_agent_in_its_key() {
        let (a, b) = (about_you("u1", "a1"), about_you("u1", "a2"));
        assert_eq!(a.key(), "about_you:2:u1");
        assert_eq!(a.key(), b.key());
        // The person is in it, length first, and it is no other list's key.
        assert_ne!(a.key(), about_you("u2", "a1").key());
        let c = person("u1", "a1", "sp1");
        let own = scope_for(&c, ScopeKind::Personal).unwrap();
        assert_ne!(a.key(), own.key());
        // The fact keeps the agent that was told.
        let t = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::tests_support::store(t.path());
        let answer = crate::remember::remember(
            &store,
            &Rules::default(),
            &call(&c, &pref("about_you"), "run1", ""),
        )
        .unwrap();
        let id = answer.split_whitespace().nth(1).unwrap();
        let f = store.get("acme", id).unwrap().unwrap();
        assert_eq!(
            (f.scope.as_str(), f.scope_key.as_str()),
            ("about_you", "about_you:2:u1")
        );
        assert_eq!(f.user_id.as_deref(), Some("u1"));
        assert_eq!(f.agent_urn.as_deref(), Some("a1"));
    }

    #[test]
    fn about_you_is_refused_in_a_shared_app() {
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        let mut app = person("u1", "a1", "sp1");
        app.app_id = "app_1".into();
        for r in [&rules, &Rules::default()] {
            let e = save(pref("about_you"), &app, r).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        }
        let e = scope_for(&app, ScopeKind::AboutYou).unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        // By id too: nothing is touched.
        let t = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::tests_support::store(t.path());
        let own = person("u1", "a1", "sp1");
        let answer =
            crate::remember::remember(&store, &rules, &call(&own, &pref("about_you"), "r", ""))
                .unwrap();
        let id = answer.split_whitespace().nth(1).unwrap().to_string();
        for args in [
            json!({"forget": id}),
            json!({"pin": id}),
            json!({"unpin": id}),
        ] {
            let e =
                crate::remember::remember(&store, &rules, &call(&app, &args, "r", "")).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
        }
        let f = store.get("acme", &id).unwrap().unwrap();
        assert!(f.retired_at.is_none() && !f.pinned);
    }

    #[test]
    fn about_you_needs_a_person_present() {
        let mut c = person("u1", "a1", "sp1");
        for source in ["broker:vam.schedule", "background:bg_1", "report:x"] {
            c.run_source = source.into();
            for args in [pref("about_you"), json!({"forget": "f_1"})] {
                let e = save(args, &c, &Rules::default()).unwrap_err();
                assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
            }
        }
    }

    #[test]
    fn about_you_needs_the_stamped_ids() {
        for (user, agent) in [("", "a1"), ("u1", ""), ("", "")] {
            let c = person(user, agent, "sp1");
            let e = save(pref("about_you"), &c, &Rules::default()).unwrap_err();
            assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
            assert!(scope_for(&c, ScopeKind::AboutYou).is_err());
            assert!(candidates(&c).unwrap().about_you.is_none());
        }
        let mut c = person("u1", "a1", "sp1");
        c.tenant.clear();
        let e = save(pref("about_you"), &c, &Rules::default()).unwrap_err();
        assert!(e.message.starts_with("memory_scope_refused:"), "{e:?}");
    }
}
