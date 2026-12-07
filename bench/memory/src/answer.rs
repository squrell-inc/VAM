//! The answer step (MBM-R13): one prompt template for every system. The question, its date and the
//! retrieved items are the only inputs; nothing about the system reaches the prompt.

use crate::normal::Question;
use crate::retrieved::Item;

pub const TEMPLATE: &str = include_str!("../prompts/answer.txt");

/// Drops the leading `#` header lines of a prompt file (source and licence notes).
pub fn body(raw: &str) -> &str {
    let mut rest = raw;
    while rest.starts_with('#') {
        rest = rest.split_once('\n').map_or("", |(_, r)| r);
    }
    rest
}

/// One-pass substitution of `{name}` placeholders: a value that itself holds `{name}` is not
/// expanded again.
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    'outer: while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        for (k, v) in vars {
            let pat = format!("{{{k}}}");
            if tail.starts_with(&pat) {
                out.push_str(v);
                rest = &tail[pat.len()..];
                continue 'outer;
            }
        }
        out.push('{');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

/// `- (<date>) <text>` per item.
pub fn items_block(items: &[Item]) -> String {
    if items.is_empty() {
        return "(none)".to_string();
    }
    items
        .iter()
        .map(|i| format!("- ({}) {}", i.date, i.text))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn build_prompt(q: &Question, items: &[Item]) -> String {
    render(
        body(TEMPLATE),
        &[
            ("question_date", &q.question_date),
            ("items", &items_block(items)),
            ("question", &q.question),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Chat, ChatModel, ScriptedChat};

    fn q() -> Question {
        Question {
            id: "q1".into(),
            user: "u".into(),
            category: Some(1),
            question_type: None,
            question: "Where is {items} going?".into(),
            answer: "Paris".into(),
            question_date: "2023-06-01".into(),
            abstention: None,
        }
    }

    fn items(t: &str) -> Vec<Item> {
        vec![Item {
            date: "2023-05-08".into(),
            text: t.into(),
        }]
    }

    #[test]
    fn every_system_gets_the_same_prompt() {
        // Same question and items: identical prompt, whatever system produced them.
        let a = build_prompt(&q(), &items("Ann flies to Paris."));
        let b = build_prompt(&q(), &items("Ann flies to Paris."));
        assert_eq!(a, b);
        assert!(a.contains("- (2023-05-08) Ann flies to Paris."));
        assert!(a.contains("Question date: 2023-06-01"));
        assert!(!a.starts_with('#'));
        // A placeholder inside the question is not expanded a second time.
        assert!(a.contains("Where is {items} going?"));
        assert!(!a.contains("{question}") && !a.contains("{question_date}"));
        // An empty retrieval still builds the same template.
        assert!(build_prompt(&q(), &[]).contains("(none)"));
    }

    #[test]
    fn usage_is_recorded() {
        let m = ScriptedChat::new(|_, _| {
            Ok(Chat {
                text: "Paris".into(),
                prompt_tokens: 41,
                completion_tokens: 2,
            })
        });
        let c = m
            .complete("model-a", &build_prompt(&q(), &items("x")), 64)
            .unwrap();
        assert_eq!((c.prompt_tokens, c.completion_tokens), (41, 2));
        assert_eq!(m.calls(), 1);
    }

    #[test]
    fn the_key_is_never_written() {
        use crate::model::OpenAiChat;
        std::env::set_var("VAM_BENCH_TEST_KEY_NEVER_WRITTEN", "sk-secret-value-123");
        let m = OpenAiChat::from_env("http://127.0.0.1:1/v1/", "VAM_BENCH_TEST_KEY_NEVER_WRITTEN")
            .unwrap();
        let shown = format!("{m:?}");
        assert!(!shown.contains("sk-secret-value-123"));
        std::env::remove_var("VAM_BENCH_TEST_KEY_NEVER_WRITTEN");
        let e = OpenAiChat::from_env("https://x.invalid", "VAM_BENCH_TEST_KEY_NEVER_WRITTEN")
            .unwrap_err();
        assert!(e.contains("VAM_BENCH_TEST_KEY_NEVER_WRITTEN") && !e.contains("sk-"));
        // The request body carries the model and prompt, never the key.
        let body = OpenAiChat::request_body("m", "p", 8);
        assert!(!body.contains("sk-secret"));
    }
}
