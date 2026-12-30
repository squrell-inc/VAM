use vam_memory::embed::{MockEmbedder, Reason};

use super::*;
use crate::model::ScriptedChat;

const DIMS: u32 = 64;

fn config() -> EmbeddingConfig {
    EmbeddingConfig::from_flags(Some("m"), Some("m"), Some("mock"), Some(DIMS))
        .unwrap()
        .unwrap()
}

fn list(name: &str) -> Set {
    load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(name)).unwrap()
}

fn first() -> Set {
    list("suggest/set.json")
}

fn models() -> Vec<AnswerModel> {
    let model = |name: &str, samples| AnswerModel {
        name: name.to_string(),
        samples,
        price: price(name).unwrap(),
    };
    vec![model(HAIKU, 1), model(OPUS, 1)]
}

fn chat(text: &str) -> Result<Chat, String> {
    Ok(Chat {
        text: text.to_string(),
        prompt_tokens: 10,
        completion_tokens: 5,
    })
}

/// Answers name whether they saw the note; the judge finds the noted one better and following.
fn scripted() -> ScriptedChat {
    ScriptedChat::new(|model, prompt| {
        if model != JUDGE {
            return chat(if prompt.contains("Harness note") {
                "with it"
            } else {
                "without it"
            });
        }
        let facts = prompt
            .lines()
            .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()) && l.contains(". "))
            .count();
        let a_noted = prompt.contains("Answer A:\n<<<\nwith it");
        let yes = vec![true; facts];
        let no = vec![false; facts];
        let (better, a, b) = if a_noted {
            ("A", yes, no)
        } else {
            ("B", no, yes)
        };
        chat(&json!({"better": better, "a_follows": a, "b_follows": b}).to_string())
    })
}

fn run_with(embedder: &dyn Embedder, cap: f64, chat: &dyn Converse) -> Outcome {
    let config = config();
    let meaning = Meaning {
        config: &config,
        embedder,
        key: "k",
    };
    let lines = Mutex::new(Vec::new());
    let result = evaluate(
        &first(),
        &list("suggest/set-2.json"),
        &models(),
        JUDGE,
        cap,
        &meaning,
        chat,
        &|line| lines.lock().unwrap().push(line.to_string()),
    )
    .unwrap();
    Outcome {
        lines: lines.into_inner().unwrap(),
        result,
    }
}

struct Outcome {
    lines: Vec<String>,
    result: Value,
}

fn searched(embedder: &dyn Embedder, budget: &Budget) -> Search {
    let config = config();
    let meaning = Meaning {
        config: &config,
        embedder,
        key: "k",
    };
    search(&first(), &meaning, budget).unwrap()
}

/// Fails for any text that starts with "Write".
struct FailsSome(MockEmbedder);

impl Embedder for FailsSome {
    fn embed(
        &self,
        key: Option<&str>,
        texts: &[String],
        limit: Duration,
    ) -> Result<Embedded, EmbedFail> {
        if texts.len() == 1 && texts[0].starts_with("Write this") {
            return Err(EmbedFail::new(Reason::Timeout, true, key, "slow"));
        }
        self.0.embed(key, texts, limit)
    }
}

#[test]
fn it_stops_at_the_cap() {
    let model = scripted();
    let out = run_with(&MockEmbedder::new(64), 0.005, &model);
    assert_eq!(out.result["partial"], true);
    assert!(out.result["cost_usd"].as_f64().unwrap() <= 0.005);
    let all = scripted();
    run_with(&MockEmbedder::new(64), 2.0, &all);
    assert!(model.calls() < all.calls(), "{}", model.calls());
}

#[test]
fn an_unpriced_model_is_refused() {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        o: Options,
    }
    let options = |args: &[&str]| Cli::parse_from([&["x"], args].concat()).o;
    let err = run(&options(&["--answer-model", "nobody/unknown"])).unwrap_err();
    assert!(err.contains("no price"), "{err}");
    let err = run(&options(&["--judge-model", "nobody/unknown"])).unwrap_err();
    assert!(err.contains("no price"), "{err}");
    let err = run(&options(&["--embedding-model", "nobody/unknown"])).unwrap_err();
    assert!(err.contains("no price"), "{err}");
    let models = answer_models(&options(&[])).unwrap();
    let shape: Vec<(&str, u32)> = models
        .iter()
        .map(|m| (m.name.as_str(), m.samples))
        .collect();
    assert_eq!(shape, [(HAIKU, 3), (OPUS, 1)]);
}

#[test]
fn a_partial_run_never_passes() {
    let out = run_with(&MockEmbedder::new(64), 2.0, &scripted());
    assert_eq!(out.result["partial"], false);
    assert_eq!(out.result["pass"]["answers"], true);
    let out = run_with(&MockEmbedder::new(64), 0.02, &scripted());
    assert_eq!(out.result["partial"], true);
    assert_eq!(
        out.result["pass"],
        json!({"search": false, "answers": false})
    );
    for score in out.result["scores"].as_array().unwrap() {
        assert_eq!(
            (&score["better"], &score["no_worse"]),
            (&json!(false), &json!(false))
        );
    }
}

#[test]
fn a_fallback_to_words_is_a_failure() {
    let budget = Budget::new(1.0);
    let found = searched(&FailsSome(MockEmbedder::new(64)), &budget);
    assert!(found.messages[0].fell_back);
    assert!(found.messages[0].cosines.is_empty());
    assert!(!found.messages[1].fell_back);
    let s = budget.lock();
    assert_eq!(s.failed, [1, 0]);
    assert_eq!(s.calls, [first().facts.len() + 40, 0]);
}

#[test]
fn the_search_by_meaning_uses_the_embedder() {
    let budget = Budget::new(1.0);
    let found = searched(&MockEmbedder::new(64), &budget);
    assert_eq!(found.messages.len(), 40);
    assert!(budget.lock().usd > 0.0);
    // The picking rules of the bar give what the service showed at its own bar.
    assert!(found.messages.iter().any(|m| !m.shown.is_empty()));
    for message in &found.messages {
        assert!(!message.fell_back);
        assert_eq!(
            found.shown_at(message, MIN_COSINE),
            message.shown,
            "{}",
            message.text
        );
    }
}

#[test]
fn scores_are_printed_for_every_fact() {
    let out = run_with(&MockEmbedder::new(64), 2.0, &scripted());
    for message in out.result["lists"][0].as_array().unwrap() {
        assert_eq!(
            message["cosines"].as_object().unwrap().len(),
            first().facts.len()
        );
    }
    let shown = out.lines.iter().find(|l| l.contains("shown: [")).unwrap();
    for fact in first().facts {
        assert!(shown.contains(&format!("{} ", fact.key)), "{}", fact.key);
    }
}

/// A list made by hand: each message's cosines to the facts `a` and `b`.
fn made(messages: &[(&[&str], f32, f32)]) -> Search {
    let fact = |key: &str| Fact {
        key: key.into(),
        id: key.into(),
        date: "2027-01-01".into(),
        scope: "personal".into(),
        text: key.into(),
    };
    Search {
        facts: vec![fact("a"), fact("b")],
        messages: messages
            .iter()
            .map(|(fits, a, b)| Searched {
                text: "m".into(),
                fits: fits.iter().map(|f| f.to_string()).collect(),
                shown: vec![],
                cosines: [("a".to_string(), *a), ("b".to_string(), *b)].into(),
                ms: Some(1),
                fell_back: false,
            })
            .collect(),
    }
}

#[test]
fn the_bar_is_the_lowest_that_passes() {
    let mut messages: Vec<(&[&str], f32, f32)> = vec![(&["a"], 0.6, 0.1); 10];
    // Two messages that nothing fits score 0.3 and 0.4: one of them may get a fact.
    messages.push((&[], 0.3, 0.0));
    messages.push((&[], 0.4, 0.0));
    let found = made(&messages);
    let value = lowest_bar(&found).unwrap();
    assert!((value - 0.31).abs() < 1e-6, "{value}");
    let bar = set_the_bar(&found, &made(&[(&["a"] as &[&str], 0.6, 0.1); 4]));
    assert!(bar.passes, "{bar:?}");
    // The second list fails: the bar is not moved to fit it.
    let bar = set_the_bar(&found, &made(&[(&["a"] as &[&str], 0.6, 0.1); 3]));
    assert!(!bar.passes);
    assert_eq!(bar.value, Some(value));
}

#[test]
fn no_bar_is_said_when_none_passes() {
    // Only wrong facts at the top score: no value is both right and speaking, and at a bar that
    // shows nothing too few messages get a fact.
    let found = made(&[(&["a"], 0.1, 1.0), (&[], 1.0, 1.0), (&[], 1.0, 1.0)]);
    let bar = set_the_bar(&found, &found);
    assert_eq!(bar.value, None);
    assert!(!bar.passes);
}

#[test]
fn the_note_is_vamds_own() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/vam-orchestrator/src");
    let vamd = std::fs::read_to_string(root.join("suggested_memories.rs")).unwrap();
    let mine = include_str!("../answers.rs");
    let item = |source: &str, start: &str, end: &str| {
        let from = source.find(start).unwrap_or_else(|| panic!("{start}"));
        let len = source[from..].find(end).unwrap();
        source[from..from + len].to_string()
    };
    for (start, end) in [
        ("const HEAD: &str", "\";\n"),
        ("const SOURCE: &str", ";\n"),
        ("const MAX_FACTS: usize", ";\n"),
        ("const MAX_LINES_BYTES: usize", ";\n"),
        ("fn one_line(", "\n}\n"),
    ] {
        assert_eq!(item(mine, start, end), item(&vamd, start, end));
    }
    assert!(vamd.contains("\"- {} ({}, {}): {}\""));
    assert!(vamd.contains(
        "\"{HEAD}\\n{}\",\n        crate::hook_context::fence_from(SOURCE, SOURCE, lines)"
    ));
    // The fence's nonce and kind, as `fence_from` makes them.
    let hook = std::fs::read_to_string(root.join("hook_context.rs")).unwrap();
    let fence_from = item(&hook, "pub(crate) fn fence_from(", "\n}\n");
    for part in [
        "hasher.update(id_key.as_bytes());\n    hasher.update([0u8]);\n    hasher.update(content.as_bytes());",
        "&digest[..16]",
        "VendorTextKind::ToolResult",
    ] {
        assert!(fence_from.contains(part), "{part}");
    }
    let fact = Fact {
        key: "k".into(),
        id: "f_1".into(),
        date: "2027-01-15".into(),
        scope: "personal".into(),
        text: "Lunch is\nvegetarian".into(),
    };
    let note = note(&[&fact]);
    assert!(note.starts_with(&format!("{HEAD}\n")));
    assert!(note.contains("- f_1 (2027-01-15, personal): Lunch is vegetarian"));
    let turns = request("Order lunch", Some(&note));
    let roles: Vec<&str> = turns.iter().map(|t| t.role).collect();
    assert_eq!(roles, ["system", "user", "user"]);
    assert_eq!(
        (turns[1].content.as_str(), &turns[2].content),
        ("Order lunch", &note)
    );
}

fn a_pair(facts: &[&str]) -> Pair {
    Pair {
        model: 0,
        message: 0,
        sample: 0,
        text: "Order lunch".into(),
        facts: facts.iter().map(|f| f.to_string()).collect(),
        note: "[Harness note: secret]".into(),
    }
}

#[test]
fn the_judge_never_sees_which_had_the_note() {
    let model = ScriptedChat::new(|_, prompt| {
        for word in [
            "Harness note",
            "with the note",
            "without",
            "saved fact",
            HAIKU,
        ] {
            assert!(!prompt.contains(word), "{word}: {prompt}");
        }
        chat(r#"{"better":"tie","a_follows":[true],"b_follows":[true]}"#)
    });
    let judge = (JUDGE, price(JUDGE).unwrap());
    let budget = Budget::new(1.0);
    let pair = a_pair(&["Lunch is vegetarian"]);
    for note_is_a in [true, false] {
        judge_once(&model, &budget, judge, &pair, ("one", "two"), note_is_a).unwrap();
    }
    // The two orders differ only in which text is A: nothing else says which had the note.
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let keep = seen.clone();
    let model = ScriptedChat::new(move |_, prompt| {
        keep.lock().unwrap().push(prompt.to_string());
        chat(r#"{"better":"tie","a_follows":[true],"b_follows":[true]}"#)
    });
    for note_is_a in [true, false] {
        judge_once(&model, &budget, judge, &pair, ("one", "two"), note_is_a).unwrap();
    }
    let seen = seen.lock().unwrap();
    let swapped = seen[0]
        .replace("\none\n", "\n#\n")
        .replace("\ntwo\n", "\none\n")
        .replace("\n#\n", "\ntwo\n");
    assert_ne!(seen[0], seen[1]);
    assert_eq!(swapped, seen[1]);
    assert!(judge_prompt("m", &[], "a", "b").contains("no saved fact matters here"));
}

#[test]
fn both_orders_are_judged() {
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let keep = seen.clone();
    let model = ScriptedChat::new(move |model, prompt| {
        if model != JUDGE {
            let noted = prompt.contains("Harness note");
            return chat(if noted { "NOTED" } else { "PLAIN" });
        }
        keep.lock().unwrap().push(prompt.to_string());
        chat(r#"{"better":"A","a_follows":[true],"b_follows":[false]}"#)
    });
    let judge = (JUDGE, price(JUDGE).unwrap());
    let done = ask(
        &model,
        &Budget::new(1.0),
        &models(),
        judge,
        vec![a_pair(&["f"])],
        &|_| {},
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].contains("Answer A:\n<<<\nPLAIN") && seen[1].contains("Answer A:\n<<<\nNOTED"));
    // A judge that always says A is a tie, and no fact counts as followed.
    let v = done[0].verdict().unwrap();
    assert_eq!(v.better, Side::Tie);
    assert_eq!(
        (v.note_follows, v.plain_follows),
        (vec![false], vec![false])
    );
    // A broken reply is asked once more, then the call has failed.
    let broken = ScriptedChat::new(|_, _| chat("A is better"));
    let budget = Budget::new(1.0);
    let pair = a_pair(&["f"]);
    assert!(judge_once(&broken, &budget, judge, &pair, ("a", "b"), true).is_none());
    let s = budget.lock();
    assert_eq!((broken.calls(), s.failed, s.calls), (2, [0, 1], [0, 1]));
}

fn verdict(better: Side, note: bool, plain: bool) -> Verdict {
    Verdict {
        better,
        note_follows: vec![note],
        plain_follows: vec![plain],
    }
}

#[test]
fn the_line_for_better() {
    let score = |note_only: usize, wins: usize, losses: usize| {
        let mut s = ModelScore {
            fit_planned: 20,
            none_planned: 20,
            ..Default::default()
        };
        for i in 0..20 {
            let better = if i < wins {
                Side::Note
            } else if i < wins + losses {
                Side::Plain
            } else {
                Side::Tie
            };
            s.add(true, &verdict(better, i < note_only, false));
        }
        s.is_better()
    };
    assert!(score(4, 2, 1));
    assert!(!score(3, 2, 1), "15 points are not 20");
    assert!(!score(20, 2, 2), "as many losses as wins");
    assert!(!ModelScore::default().is_better());
}

#[test]
fn the_line_for_no_worse() {
    let score = |wins: usize, losses: usize| {
        let mut s = ModelScore {
            fit_planned: 20,
            none_planned: 20,
            ..Default::default()
        };
        for i in 0..20 {
            let better = if i < wins {
                Side::Note
            } else if i < wins + losses {
                Side::Plain
            } else {
                Side::Tie
            };
            s.add(false, &verdict(better, false, false));
        }
        s.is_no_worse()
    };
    assert!(score(0, 2));
    assert!(!score(0, 3));
    assert!(score(3, 5));
    assert!(!ModelScore::default().is_no_worse());
}

#[test]
fn orders_that_disagree_are_a_tie() {
    let note = read_verdict(
        r#"{"better":"A","a_follows":[true],"b_follows":[true]}"#,
        1,
        true,
    );
    let plain = read_verdict(
        r#"{"better":"A","a_follows":[true],"b_follows":[false]}"#,
        1,
        false,
    );
    let v = both(&note.unwrap(), &plain.unwrap());
    assert_eq!(v.better, Side::Tie);
    assert_eq!((v.note_follows, v.plain_follows), (vec![false], vec![true]));
    for broken in [
        "A",
        r#"{"better":"C","a_follows":[],"b_follows":[]}"#,
        r#"{"better":"A","a_follows":[true],"b_follows":[]}"#,
    ] {
        assert!(read_verdict(broken, 0, true).is_none(), "{broken}");
    }
}

#[test]
fn the_wait_is_counted() {
    let mut ms: Vec<u64> = (1..=18).map(|i| i * 10).collect();
    ms.extend([1000, 1500]);
    assert_eq!(
        wait_of(ms),
        Wait {
            calls: 20,
            half_ms: 100,
            nineteen_of_twenty_ms: 1000,
            over: 2
        }
    );
    let out = run_with(&MockEmbedder::new(64), 2.0, &scripted());
    assert_eq!(out.result["wait"]["calls"], 60);
    assert!(out.result["scores"][0]["added_input_tokens"].is_number());
}

#[test]
fn each_part_has_its_own_five_in_a_hundred() {
    let budget = Budget::new(1.0);
    for i in 0..100 {
        budget.count(Part::Search, i >= 5);
        budget.count(Part::Answers, i >= 6);
    }
    assert!(budget.sound(Part::Search), "5 of 100 is within");
    assert!(!budget.sound(Part::Answers), "6 of 100 is not");
    // Many good calls of the other part hide nothing.
    for _ in 0..1000 {
        budget.count(Part::Search, true);
    }
    assert!(!budget.sound(Part::Answers));
}

#[test]
fn failed_searches_do_not_hide_among_the_answers() {
    let out = run_with(&FailsSome(MockEmbedder::new(64)), 2.0, &scripted());
    assert_eq!(out.result["failed_calls"], 1);
    // Every embedding of a message fails: the answers part stays clean, the search does not pass.
    struct FailsMessages(MockEmbedder, Vec<String>);
    impl Embedder for FailsMessages {
        fn embed(
            &self,
            key: Option<&str>,
            texts: &[String],
            limit: Duration,
        ) -> Result<Embedded, EmbedFail> {
            if self.1.contains(&texts[0]) {
                return Err(EmbedFail::new(Reason::Timeout, true, key, "slow"));
            }
            self.0.embed(key, texts, limit)
        }
    }
    let some = first()
        .messages
        .iter()
        .take(10)
        .map(|m| m.text.clone())
        .collect();
    let out = run_with(
        &FailsMessages(MockEmbedder::new(64), some),
        2.0,
        &scripted(),
    );
    assert_eq!(out.result["pass"]["search"], false);
}

#[test]
fn a_line_needs_its_pairs_judged() {
    let score = |fit: usize, none: usize| {
        let mut s = ModelScore {
            fit_planned: 100,
            none_planned: 20,
            ..Default::default()
        };
        for _ in 0..fit {
            s.add(true, &verdict(Side::Note, true, false));
        }
        for _ in 0..none {
            s.add(false, &verdict(Side::Tie, false, false));
        }
        (s.is_better(), s.is_no_worse())
    };
    assert_eq!(score(95, 19), (true, true));
    assert_eq!(score(94, 18), (false, false));
}

#[test]
fn a_failed_embedding_is_charged_at_its_worst() {
    let text = vec!["x".repeat(1000)];
    let worst = 1000.0 * EMBEDDING_USD_PER_M / 1e6;
    let fails = FailsSome(MockEmbedder::new(64));
    let budget = Budget::new(1.0);
    let watched = Watched {
        inner: &fails,
        dims: 64,
        budget: &budget,
        seen: Mutex::new(Vec::new()),
    };
    let bad = vec![format!("Write this{}", "x".repeat(990))];
    assert!(watched
        .embed(Some("k"), &bad, Duration::from_secs(1))
        .is_err());
    assert!((budget.lock().usd - worst).abs() < 1e-12);
    // No room for the worst case: the request is not sent.
    let small = Budget::new(worst / 2.0);
    let watched = Watched {
        inner: &fails,
        dims: 64,
        budget: &small,
        seen: Mutex::new(Vec::new()),
    };
    assert!(watched
        .embed(Some("k"), &text, Duration::from_secs(1))
        .is_err());
    assert!(small.partial() && watched.take().is_empty());
}

#[test]
fn a_pass_names_haiku_and_opus() {
    let score = |model: &str, ok: bool| ModelScore {
        model: model.into(),
        better: ok,
        no_worse: ok,
        ..Default::default()
    };
    assert_eq!(
        answers_pass(&[score(HAIKU, true), score(OPUS, true)]),
        Some(true)
    );
    assert_eq!(
        answers_pass(&[score(HAIKU, true), score(OPUS, false)]),
        Some(false)
    );
    assert_eq!(
        answers_pass(&[score(HAIKU, true), score("other", true)]),
        None
    );
}
