//! The pinned brief (MPB-R2 to MPB-R5, MPB-R14 to MPB-R16): the `OnRequest` answer. One
//! `ContextBlock` that lists the caller's live pinned facts, read-only, at most 1 KB. Scope keys
//! come from the host-stamped `CallerContext` only; a shared-App run never reads personal facts.

use vam_spec::v1::{Citation, ContextBlock, HookDisposition, OnRequestResponse};

use crate::gate::{self, Caller, ScopeKind};
use crate::rules::Rules;
use crate::store::{valid_tenant, Fact, Scope, Store};

/// The block's content is at most this many bytes (MPB-R14).
pub const MAX_BYTES: usize = 1024;
const HEADER: &str = "Pinned facts (newest first):";

/// What the broker answers to `OnRequest`.
#[derive(Debug, Clone, PartialEq)]
pub enum Brief {
    /// Disposition `OK` with one block.
    Block(Box<ContextBlock>),
    /// Disposition `OK` with no block: nothing to gather (MPB-R16).
    Empty,
    /// Disposition `DEGRADED` with no block: the brief could not be built (MPB-R5).
    Degraded,
}

impl Brief {
    pub fn into_response(self) -> OnRequestResponse {
        let (injected_context, disposition) = match self {
            Brief::Block(b) => (vec![*b], HookDisposition::Ok),
            Brief::Empty => (vec![], HookDisposition::Ok),
            Brief::Degraded => (vec![], HookDisposition::Degraded),
        };
        OnRequestResponse {
            error: None,
            injected_context,
            disposition: disposition as i32,
        }
    }
}

/// The scope keys the caller may read, or `Err(())` when one it may read lacks its ids.
fn readable_scopes(caller: &Caller, rules: &Rules) -> Result<Vec<Scope>, ()> {
    let mut scopes = Vec::new();
    // A shared-App run (`app_id` set) never gets personal facts, whatever the rules say.
    if caller.app_id.is_empty() {
        scopes.push(gate::scope_for(caller, ScopeKind::Personal).map_err(|_| ())?);
        if rules.about_you_on() {
            scopes.push(gate::scope_for(caller, ScopeKind::AboutYou).map_err(|_| ())?);
        }
    }
    if !caller.space.is_empty()
        && rules.space_memory
        && (caller.app_id.is_empty() || rules.shared_app_memory)
    {
        scopes.push(gate::scope_for(caller, ScopeKind::Space).map_err(|_| ())?);
    }
    Ok(scopes)
}

/// Build the brief. Writes nothing: no event, no `last_used`, no retire pass (MPB-R4); a triggered
/// run (`run_source` set) gets the owner's pins like any other. The log line names counts only.
pub fn build(store: &Store, rules: &Rules, caller: &Caller) -> Brief {
    let Ok(scopes) = readable_scopes(caller, rules) else {
        tracing::warn!("memory brief degraded: a readable scope lacks its ids");
        return Brief::Degraded;
    };
    if scopes.is_empty() {
        return Brief::Empty;
    }
    if !valid_tenant(&caller.tenant) {
        tracing::warn!("memory brief degraded: the caller has no valid tenant");
        return Brief::Degraded;
    }
    let mut facts: Vec<Fact> = Vec::new();
    for scope in &scopes {
        match store.live_pinned(&caller.tenant, scope) {
            Ok(mut f) => facts.append(&mut f),
            Err(e) => {
                // The cause is a store error, never fact text.
                tracing::error!(error = %e, "memory brief degraded: the store failed");
                return Brief::Degraded;
            }
        }
    }
    // One list, newest first, ties by id (MPB-R3).
    facts.sort_by(|a, b| {
        b.valid_from
            .cmp(&a.valid_from)
            .then_with(|| a.id.cmp(&b.id))
    });
    let shown = render(&facts);
    tracing::info!(
        pinned = facts.len(),
        shown = shown.is_some(),
        "memory brief built"
    );
    match shown {
        Some(block) => Brief::Block(Box::new(block)),
        None => Brief::Empty,
    }
}

/// One fact line. Line breaks in the text become spaces, so a fact stays one line.
fn line(f: &Fact) -> String {
    let date = f.valid_from.get(..10).unwrap_or(&f.valid_from);
    let text: String = f
        .text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    format!("- {} ({date}, {}): {text}", f.id, f.scope)
}

fn more_line(dropped: usize) -> String {
    format!("+{dropped} older pinned facts not shown.")
}

/// The block for facts already in order, or `None` when there are none or not even the newest one
/// fits (a fact is never cut). Whole facts only, with the `+<n> ... not shown.` line inside the
/// same 1024 bytes (MPB-R14).
fn render(facts: &[Fact]) -> Option<ContextBlock> {
    let lines: Vec<String> = facts.iter().map(line).collect();
    let n = lines.len();
    let mut best = None;
    let mut len = HEADER.len();
    for k in 1..=n {
        len += 1 + lines[k - 1].len();
        let total = if k < n {
            len + 1 + more_line(n - k).len()
        } else {
            len
        };
        if total <= MAX_BYTES {
            best = Some(k);
        }
        if len > MAX_BYTES {
            break;
        }
    }
    let k = best?;
    let mut content = HEADER.to_string();
    for l in &lines[..k] {
        content.push('\n');
        content.push_str(l);
    }
    if k < n {
        content.push('\n');
        content.push_str(&more_line(n - k));
    }
    debug_assert!(content.len() <= MAX_BYTES);
    Some(ContextBlock {
        content,
        citations: facts[..k]
            .iter()
            .map(|f| Citation {
                label: f.id.clone(),
                ..Default::default()
            })
            .collect(),
        source_file: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use crate::store::tests_support::store as test_store;
    use crate::store::NewFact;
    use crate::testkit::person;
    use chrono::Duration;

    struct Fixture {
        store: Store,
        clock: TestClock,
        _dir: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let (store, clock) = test_store(dir.path());
        Fixture {
            store,
            clock,
            _dir: dir,
        }
    }

    fn personal() -> Scope {
        Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    fn space() -> Scope {
        Scope::Space {
            space_id: "sp1".into(),
        }
    }

    impl Fixture {
        fn save(&self, scope: Scope, text: &str, pin: bool) -> Fact {
            let lobe = scope.kind().to_string();
            self.store
                .save_fact(
                    "acme",
                    &NewFact {
                        scope,
                        text: text.into(),
                        category: "preference".into(),
                        lobe,
                        run_id: None,
                        thread_id: None,
                        pin,
                    },
                )
                .unwrap()
        }

        fn next_day(&self) {
            self.clock.advance(Duration::days(1));
        }
    }

    fn block(b: Brief) -> ContextBlock {
        match b {
            Brief::Block(b) => *b,
            other => panic!("expected a block, got {other:?}"),
        }
    }

    fn labels(b: &ContextBlock) -> Vec<String> {
        b.citations.iter().map(|c| c.label.clone()).collect()
    }

    #[test]
    fn personal_and_space_pins_are_gathered() {
        let f = fixture();
        let p = f.save(personal(), "Reply in German", true);
        f.next_day();
        let s = f.save(space(), "Invoices go to finance", true);
        // An unpinned fact and another person's pin stay out.
        f.save(personal(), "Likes tea", false);
        f.save(
            Scope::Personal {
                user_id: "u2".into(),
                agent_urn: "a1".into(),
            },
            "Other person",
            true,
        );
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        assert_eq!(labels(&b), vec![s.id, p.id]);
        assert!(!b.content.contains("tea") && !b.content.contains("Other person"));
    }

    #[test]
    fn a_shared_app_gets_space_pins_only() {
        let f = fixture();
        f.save(personal(), "Reply in German", true);
        let s = f.save(space(), "Invoices go to finance", true);
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        let mut app = person("u1", "a1", "sp1");
        app.app_id = "app_1".into();
        let b = block(build(&f.store, &rules, &app));
        assert_eq!(labels(&b), vec![s.id]);
        assert!(!b.content.contains("German"));
        // A shared App with empty user and agent still gets the Space brief, not a degraded one.
        let mut anon = person("", "", "sp1");
        anon.app_id = "app_1".into();
        assert!(matches!(build(&f.store, &rules, &anon), Brief::Block(_)));
    }

    #[test]
    fn space_pins_follow_the_rules_file() {
        let f = fixture();
        f.save(space(), "Invoices go to finance", true);
        let me = person("u1", "a1", "sp1");
        // space_memory off: a personal run gets no Space pins.
        let off = Rules {
            space_memory: false,
            ..Rules::default()
        };
        assert_eq!(build(&f.store, &off, &me), Brief::Empty);
        // shared_app_memory off (the default): a shared App gets nothing.
        let mut app = me.clone();
        app.app_id = "app_1".into();
        assert_eq!(build(&f.store, &Rules::default(), &app), Brief::Empty);
        // shared_app_memory on but space_memory off: still nothing.
        let both = Rules {
            space_memory: false,
            shared_app_memory: true,
            ..Rules::default()
        };
        assert_eq!(build(&f.store, &both, &app), Brief::Empty);
        // Both on: the Space pins.
        let on = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        assert!(matches!(build(&f.store, &on, &app), Brief::Block(_)));
    }

    #[test]
    fn the_block_lists_facts_newest_first() {
        let f = fixture();
        let old = f.save(personal(), "Reply in German", true);
        f.next_day();
        let new = f.save(space(), "Invoices go to finance", true);
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        assert_eq!(
            b.content,
            format!(
                "Pinned facts (newest first):\n- {} (2026-01-02, space): Invoices go to finance\n- {} (2026-01-01, personal): Reply in German",
                new.id, old.id
            )
        );
        // Same instant: ties by id.
        let g = fixture();
        let a = g.save(personal(), "one", true);
        let c = g.save(personal(), "two", true);
        let b = block(build(
            &g.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        let mut want = vec![a.id, c.id];
        want.sort();
        assert_eq!(labels(&b), want);
        // A line break in the text keeps the fact on one line.
        let h = fixture();
        h.save(personal(), "line one\nline two", true);
        let b = block(build(
            &h.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        assert_eq!(b.content.lines().count(), 2);
    }

    fn many(f: &Fixture, n: usize) -> Vec<Fact> {
        (0..n)
            .map(|i| {
                f.next_day();
                f.save(
                    personal(),
                    &format!("fact {i:02} {}", "x".repeat(100)),
                    true,
                )
            })
            .collect()
    }

    #[test]
    fn newest_first_whole_facts_fit_1_kb() {
        let f = fixture();
        let saved = many(&f, 20);
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        assert!(b.content.len() <= MAX_BYTES, "{}", b.content.len());
        let shown = b.citations.len();
        assert!(shown > 0 && shown < 20);
        // The newest facts, in order, each whole.
        let want: Vec<String> = saved
            .iter()
            .rev()
            .take(shown)
            .map(|x| x.id.clone())
            .collect();
        assert_eq!(labels(&b), want);
        for c in &b.citations {
            let l = b.content.lines().find(|l| l.contains(&c.label)).unwrap();
            assert!(l.ends_with(&"x".repeat(100)), "{l}");
        }
        // One more fact would not have fitted.
        let next_line = line(&saved[saved.len() - 1 - shown]);
        let footer = more_line(20 - shown - 1);
        assert!(
            b.content.len() + 1 + next_line.len() > MAX_BYTES || {
                // Or it would have fitted only without room for the footer line.
                b.content.len() - more_line(20 - shown).len() + next_line.len() + 1 + footer.len()
                    > MAX_BYTES
            }
        );
        // A few short facts fit whole with no more-line.
        let g = fixture();
        many_short(&g, 3);
        let b = block(build(
            &g.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        assert_eq!(b.citations.len(), 3);
        assert!(!b.content.contains("not shown"));
    }

    fn many_short(f: &Fixture, n: usize) {
        for i in 0..n {
            f.next_day();
            f.save(personal(), &format!("short {i}"), true);
        }
    }

    #[test]
    fn the_more_line_counts_the_dropped_facts() {
        let f = fixture();
        many(&f, 20);
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        let dropped = 20 - b.citations.len();
        let last = b.content.lines().last().unwrap();
        assert_eq!(last, format!("+{dropped} older pinned facts not shown."));
        assert!(b.content.len() <= MAX_BYTES);
        // A fact over 1 KB (multibyte text) is never cut: nothing fits, so no block.
        let g = fixture();
        g.save(personal(), &"\u{00e9}".repeat(300), true);
        let mut big = Fact {
            text: "\u{00e9}".repeat(600),
            ..g.store.live_pinned("acme", &personal()).unwrap().remove(0)
        };
        assert!(render(std::slice::from_ref(&big)).is_none());
        big.text = "ok".into();
        assert!(render(&[big]).is_some());
    }

    #[test]
    fn one_citation_per_fact_shown() {
        let f = fixture();
        let saved = many(&f, 3);
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        let want: Vec<String> = saved.iter().rev().map(|x| x.id.clone()).collect();
        assert_eq!(labels(&b), want);
        // In line order, and each label is on its line.
        for (l, c) in b.content.lines().skip(1).zip(&b.citations) {
            assert!(l.starts_with(&format!("- {} (", c.label)), "{l}");
        }
        assert!(b.citations.iter().all(|c| c.excerpt.is_empty()));
    }

    #[test]
    fn episodes_never_reach_the_brief() {
        let f = fixture();
        let me = person("u1", "a1", "sp1");
        let ep = f
            .store
            .insert_episode(
                "acme",
                &personal(),
                "My sister Mia paints",
                "2025-12-31T00:00:00Z".parse().unwrap(),
                None,
                None,
                None,
            )
            .unwrap();
        assert_eq!(build(&f.store, &Rules::default(), &me), Brief::Empty);
        // Beside a pinned fact, the block names the fact only.
        let p = f.save(personal(), "Reply in German", true);
        let b = block(build(&f.store, &Rules::default(), &me));
        let text = format!("{b:?}");
        assert!(
            text.contains(&p.id) && !text.contains(&ep) && !text.contains("Mia"),
            "{text}"
        );
    }

    #[test]
    fn no_pins_means_no_block() {
        let f = fixture();
        let me = person("u1", "a1", "sp1");
        assert_eq!(build(&f.store, &Rules::default(), &me), Brief::Empty);
        f.save(personal(), "Reply in German", false);
        assert_eq!(build(&f.store, &Rules::default(), &me), Brief::Empty);
        // A forgotten pin is gone too.
        let p = f.save(personal(), "Pinned then forgotten", true);
        f.store.retire("acme", &p.id).unwrap();
        assert_eq!(build(&f.store, &Rules::default(), &me), Brief::Empty);
        let r = Brief::Empty.into_response();
        assert_eq!(r.disposition, HookDisposition::Ok as i32);
        assert!(r.injected_context.is_empty() && r.error.is_none());
    }

    #[test]
    fn a_shared_app_with_no_space_answers_ok_without_a_block() {
        let f = fixture();
        f.save(personal(), "Reply in German", true);
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        let mut app = person("u1", "a1", "");
        app.app_id = "app_1".into();
        assert_eq!(build(&f.store, &rules, &app), Brief::Empty);
        assert_eq!(build(&f.store, &Rules::default(), &app), Brief::Empty);
    }

    #[test]
    fn a_brief_writes_nothing() {
        let f = fixture();
        let p = f.save(personal(), "Reply in German", true);
        // Long enough that a retire pass would retire an unpinned, unused fact.
        let u = f.save(personal(), "Unpinned", false);
        f.clock.advance(Duration::days(200));
        let events = f.store.events("acme").unwrap();
        let me = person("u1", "a1", "sp1");
        for _ in 0..2 {
            block(build(&f.store, &Rules::default(), &me));
        }
        assert_eq!(f.store.events("acme").unwrap(), events);
        let after = f.store.get("acme", &p.id).unwrap().unwrap();
        assert_eq!(after.last_used, None);
        let unpinned = f.store.get("acme", &u.id).unwrap().unwrap();
        assert!(unpinned.retired_at.is_none(), "no retire pass");
    }

    #[test]
    fn a_triggered_run_gets_the_owners_pins() {
        let f = fixture();
        let p = f.save(personal(), "Reply in German", true);
        let mut triggered = person("u1", "a1", "sp1");
        triggered.run_source = "broker:vam.schedule".into();
        let b = block(build(&f.store, &Rules::default(), &triggered));
        assert_eq!(labels(&b), vec![p.id]);
    }

    #[test]
    fn a_store_error_answers_degraded_without_text() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = test_store(dir.path());
        // The tenants directory is a file: opening the tenant database fails.
        let tenants = dir.path().join("tenants");
        let _ = std::fs::remove_dir_all(&tenants);
        std::fs::write(&tenants, b"not a directory").unwrap();
        let me = person("u1", "a1", "sp1");
        let b = build(&store, &Rules::default(), &me);
        assert_eq!(b, Brief::Degraded);
        let r = b.into_response();
        assert_eq!(r.disposition, HookDisposition::Degraded as i32);
        assert!(r.injected_context.is_empty() && r.error.is_none());
        // A bad tenant id is degraded too, never an error.
        let f = fixture();
        let mut bad = person("u1", "a1", "sp1");
        bad.tenant = "../x".into();
        assert_eq!(build(&f.store, &Rules::default(), &bad), Brief::Degraded);
    }

    #[test]
    fn missing_ids_answer_degraded() {
        let f = fixture();
        f.save(space(), "Invoices go to finance", true);
        for (user, agent) in [("", "a1"), ("u1", ""), ("", "")] {
            let c = person(user, agent, "sp1");
            assert_eq!(
                build(&f.store, &Rules::default(), &c),
                Brief::Degraded,
                "{user:?} {agent:?}"
            );
        }
        // No caller context at all.
        let none = Caller::from_context(None);
        assert_eq!(build(&f.store, &Rules::default(), &none), Brief::Degraded);
    }

    fn about_you() -> Scope {
        Scope::AboutYou {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    #[test]
    fn about_you_pins_join_the_list() {
        let f = fixture();
        let own = f.save(personal(), "own tea", true);
        f.next_day();
        let shared = f.save(about_you(), "reply in German", true);
        f.save(about_you(), "not pinned", false);
        f.next_day();
        let team = f.save(space(), "standup at ten", true);
        // Told to another agent of the person, seen by this one.
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u1", "a2", "sp1"),
        ));
        assert_eq!(labels(&b), [team.id.clone(), shared.id.clone()]);
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u1", "a1", "sp1"),
        ));
        assert_eq!(labels(&b), [team.id, shared.id.clone(), own.id]);
        let line = format!("- {} (2026-01-02, about_you): reply in German", shared.id);
        assert!(b.content.contains(&line), "{}", b.content);
        assert!(b.content.len() <= MAX_BYTES);
        // Another person gets none of it.
        let b = block(build(
            &f.store,
            &Rules::default(),
            &person("u2", "a1", "sp1"),
        ));
        assert_eq!(labels(&b).len(), 1);
    }

    #[test]
    fn about_you_off_has_no_pins() {
        let f = fixture();
        f.save(about_you(), "reply in German", true);
        let mut rules = Rules::default();
        rules.max_facts.about_you = 0;
        let got = build(&f.store, &rules, &person("u1", "a1", ""));
        assert_eq!(got, Brief::Empty);
    }

    #[test]
    fn an_app_never_gets_about_you_pins() {
        let f = fixture();
        f.save(about_you(), "reply in German", true);
        let team = f.save(space(), "standup at ten", true);
        let rules = Rules {
            shared_app_memory: true,
            ..Rules::default()
        };
        let mut app = person("u1", "a1", "sp1");
        app.app_id = "app_1".into();
        let b = block(build(&f.store, &rules, &app));
        assert_eq!(labels(&b), [team.id]);
        assert!(!b.content.contains("German"), "{}", b.content);
    }
}
