use std::str::FromStr;

use super::*;

fn fixed(name: &str) -> String {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vam-storage/tests/copy-format-1/"
    );
    let text = std::fs::read_to_string(format!("{folder}{name}")).unwrap();
    text.trim().to_string()
}

fn fixed_key() -> RecoveryKey {
    RecoveryKey::of(&age::x25519::Identity::from_str(&fixed("recovery-key.txt")).unwrap())
}

/// The same example as in `vam-storage`, so this command and the restore make the same code
/// (DS-R609).
#[test]
fn the_check_code_has_a_fixed_example() {
    let key = fixed_key();
    let (public, code) = key
        .secret_value()
        .split_once(':')
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .unwrap();
    assert_eq!(public, key.public());
    assert_eq!(code, fixed("check-code.txt"));
    let name = key.secret_name();
    assert_eq!(name, "copies/check-c113e1c14efe8c97");
}

#[test]
fn the_parts_asked_for_are_of_the_key() {
    for _ in 0..200 {
        let key = RecoveryKey::generate();
        let text = key.text().to_string();
        assert!(text.starts_with("AGE-SECRET-KEY-1"));
        let end = &text[text.len() - 6..];
        assert!(key.is_end(end) && key.is_end(&format!(" {} ", end.to_lowercase())));
        assert!(!key.is_end("") && !key.is_end(&text) && !key.is_end("AGE-SE"));
        let before = key.before_middle();
        assert_eq!(text.matches(before).count(), 1);
        let after = text.split_once(before).unwrap().1;
        assert!(key.is_middle(&after[..6]) && !key.is_middle(&after[1..7]));
        // The two parts don't overlap, so together they are twelve characters.
        assert!(after.len() >= 12);
    }
}

#[test]
fn debug_never_shows_the_key() {
    let key = RecoveryKey::generate();
    assert!(!format!("{key:?}").to_uppercase().contains("AGE-SECRET-KEY"));
}

#[path = "../../../tests/common/copies.rs"]
mod common;

/// Answers rightly, and keeps what was shown.
#[derive(Default)]
struct Person {
    shown: String,
    key: Option<String>,
}

impl crate::cmd::node_copies::Terminal for Person {
    fn is_there(&self) -> bool {
        true
    }
    fn show(&mut self, text: &str) -> anyhow::Result<()> {
        self.shown.push_str(text);
        self.shown.push('\n');
        self.key = self.key.take().or_else(|| common::key_in(&self.shown));
        Ok(())
    }
    fn ask(&mut self, question: &str) -> anyhow::Result<String> {
        if question.contains("yes") {
            return Ok("yes".into());
        }
        Ok(common::right_answer(self.key.as_ref().unwrap(), question))
    }
    fn clear(&mut self) -> anyhow::Result<()> {
        self.shown.clear();
        Ok(())
    }
}

/// Also when VAM refuses the settings, and none of the errors names the key (DS-R607, R609). The
/// files that the command itself writes are looked at in `cli_tests::new_key_on_a_real_terminal`.
#[test]
fn the_key_is_in_no_request_and_no_file() {
    let folder = tempfile::tempdir().unwrap();
    std::env::set_var("TMPDIR", folder.path());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for refused in [false, true] {
        let node = common::PretendNode::start(common::working_settings());
        if refused {
            let body = serde_json::json!({
                "errorCode": "copies_test_failed", "reason": "refused", "message": "no",
                "storageCode": "AccessDenied", "retryable": false,
            });
            node.state.lock().unwrap().refuse = Some((422, body));
        }
        let config = crate::config::ResolvedConfig {
            host: node.url.clone(),
            api_key: "vam_sk_test".into(),
        };
        let client = crate::client::Client::new(&config).unwrap();
        let mut person = Person::default();
        let done = runtime.block_on(crate::cmd::node_copies::new_key(
            &client,
            &mut person,
            &node.url,
            true,
        ));
        assert_eq!(done.is_err(), refused);
        let key = person.key.clone().unwrap();
        let public = age::x25519::Identity::from_str(&key).unwrap().to_public();

        let requests = node.state.lock().unwrap().requests.join("\n");
        let mut said = format!("{requests}\n{}", person.shown);
        if let Err(e) = done {
            assert!(format!("{e:#}").contains("AccessDenied"), "{e:#}");
            said.push_str(&format!("{e:#}{e:?}"));
        }
        // Not even a part of it: any eight characters after the fixed beginning.
        let said = said.to_uppercase();
        let secret = &key["AGE-SECRET-KEY-1".len()..];
        for at in 0..=secret.len() - 8 {
            assert!(!said.contains(&secret[at..at + 8]));
        }
        assert!(!said.contains("AGE-SECRET-KEY"));
        // VAM got the public half and the code, and nothing else of it.
        let sent = node.bodies("PUT /v1/secrets ");
        assert_eq!(sent.len(), 1);
        let value = sent[0]["value"].as_str().unwrap();
        let (sent_public, code) = value.split_once(':').unwrap();
        assert_eq!(sent_public, public.to_string());
        assert_eq!(code.len(), 64);
        let name = sent[0]["bindingId"].as_str().unwrap();
        assert!(name.starts_with("copies/check-") && name.len() == 29);
        assert_eq!(
            node.bodies("PUT /v1/node/copies ")[0]["key"]["recipient"],
            sent_public
        );
    }
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}
