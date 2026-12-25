//! Which copies are taken, what is asked, and which are refused (DS-R704 to R707).

use super::super::ask::Options;
use super::super::test_lab::NewMachine;
use super::super::{Build, Exit};
use super::*;
use crate::copies::test_lab::{BUCKET, DAY, FOLDER, PASSWORD};
use crate::node_copies::RESTORED;

/// The name of the set that a restore took, by what it noted.
fn taken(machine: NewMachine) -> String {
    let new = machine.started();
    let sets = new.sets().into_iter();
    let mut old = sets.filter(|set| set.why.as_deref() == Some(RESTORED));
    old.next().unwrap().name
}

/// Starts a new set in the same folder, and answers the name of the one before it.
fn start_over(old: &CopiesLab) -> String {
    let before = old.current().name;
    old.put(|change| change.start_over = true);
    before
}

/// Moves every file of a set in time.
fn stored_earlier(old: &CopiesLab, set: &str, ms: i64) {
    let inside = format!("{BUCKET}/{FOLDER}/{set}/");
    for name in old.objects().keys().filter(|n| n.starts_with(&inside)) {
        old.storage.change(name, |object| object.modified -= ms);
    }
}

#[test]
fn the_newest_set_is_taken() {
    let (old, _) = old_machine();
    let before = start_over(&old);
    old.good_round();
    // The storage's time counts, whatever the lists say.
    stored_earlier(&old, &before, DAY);
    let today = old.current().name;
    edit_set(&old, |list| list.written_at = "1999-01-01T00:00:00Z".into());
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    ran.whole().says("Other copies here:").says(&before);
    assert_eq!(taken(machine), today);
}

/// The older set has an app that the newest lacks: VAM never decides that alone, and never mixes.
#[test]
fn a_set_that_lacks_an_app_is_never_taken_silently() {
    let (old, [bills, trips]) = old_machine();
    let before = start_over(&old);
    old.delete(&bills, RemovalKind::App);
    old.good_round();
    stored_earlier(&old, &before, DAY);
    let today = old.current().name;
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::Usage);
    ran.says("1 app").says(&before).says("--set");
    assert!(all_of(&machine).is_empty());
    for (name, bills_back) in [(&today, false), (&before, true)] {
        let machine = NewMachine::beside(&old);
        let ran = machine.run(|c| c.options.set = Some(name[..8].to_string()), |_| None);
        ran.whole();
        let new = machine.started();
        assert_eq!(new.row(&bills).is_some(), bills_back);
        assert!(new.row(&trips).is_some());
    }
}

#[test]
fn a_newer_set_with_older_data_is_never_taken_silently() {
    let (old, [bills, _]) = old_machine();
    let clone = old.clone_machine();
    old.save(&bills, &[("a.db", b"bills three")]);
    old.good_round();
    // The clone goes on with its older data in a set of its own.
    let before = start_over(&clone);
    clone.good_round();
    stored_earlier(&old, &before, DAY);
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::Usage);
    ran.says("has newer data of 1 app");
    // Other data under the same number.
    clone.save(&bills, &[("a.db", b"another three")]);
    clone.good_round();
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::Usage);
    ran.says("has other data of 1 app");
}

/// Cut off half way, the storage has a set for the key before and one for the new key.
#[test]
fn a_half_done_key_change_is_named() {
    let (mut old, _) = old_machine();
    let before = old.current().name;
    let first = old.new_key();
    // Only the first app is sent again.
    let sent = std::sync::atomic::AtomicUsize::new(0);
    old.storage.before(move |request| {
        let more = request.method == "PUT"
            && !request.key.contains(&before)
            && request.key.matches('/').count() > 3
            && sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 3;
        more.then(|| Fault::Answer(503, "SlowDown".into()))
    });
    old.round();
    old.storage.no_hook();
    for key in [&first, &old.key] {
        let mut machine = NewMachine::beside(&old);
        machine.key =
            vam_storage::copy_format::RecoveryKey::parse(&crate::copies::test_lab::secret(key))
                .unwrap();
        let ran = machine.restore();
        assert_eq!(ran.exit(), Exit::Usage, "{}", ran.text());
        ran.says("may hold newer apps")
            .says("a change of the key is done app by app");
    }
}

#[test]
fn each_refusal_has_its_own_words() {
    // No copies at all.
    let empty = CopiesLab::new();
    let ran = NewMachine::beside(&empty).restore();
    assert_eq!(ran.exit(), Exit::NoCopies);
    ran.says("There are no copies in this folder");

    // Another key.
    let (old, _) = old_machine();
    let mut machine = NewMachine::beside(&old);
    machine.key = vam_storage::copy_format::RecoveryKey::generate();
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::Auth);
    ran.says("doesn't open these copies");

    // Locked for this key, and signed by nobody who has it.
    let list = read_set(&old);
    let other = vam_storage::copy_format::RecoveryKey::generate();
    let bytes = list.make(&old.key.lock_key(), &other.check_code()).unwrap();
    let place = format!("{}/list", set_path(&old));
    old.storage.place(&place, &bytes, Some(&list.list_id));
    let ran = NewMachine::beside(&old).restore();
    assert_eq!(ran.exit(), Exit::Auth);
    ran.says("weren't signed with it");

    // A damaged list of people.
    old.storage.place(&place, b"no list", Some(&list.list_id));
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::Failure);
    ran.says("nobody would own the apps");
    assert!(all_of(&machine).is_empty());

    // A password that the storage refuses.
    old.storage
        .before(|_| Some(Fault::Answer(403, "SignatureDoesNotMatch".into())));
    let ran = NewMachine::beside(&old).restore();
    assert_eq!(ran.exit(), Exit::Auth);
    ran.says("refuses VAM's access key or password");
    old.storage
        .before(|_| Some(Fault::Answer(404, "NoSuchBucket".into())));
    assert_eq!(NewMachine::beside(&old).restore().exit(), Exit::NoCopies);
    old.storage.before(|_| Some(Fault::Silence));
    assert_eq!(NewMachine::beside(&old).restore().exit(), Exit::Unreachable);
}

#[test]
fn the_question_names_times_admins_and_other_sets() {
    let (old, _) = old_machine();
    old.add_user("ben");
    old.sql("UPDATE users SET role = 'org_admin' WHERE user_id = 'ben'");
    old.good_round();
    let before = start_over(&old);
    old.good_round();
    stored_earlier(&old, &before, DAY);
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    let ran = machine.restore();
    ran.whole();
    for part in [
        "This machine is empty:",
        &old.current().name,
        "2 apps, 2 people",
        "People list from:",
        "Newest change:",
        "bills  alice",
        "alice, ben (org admins), and the operator",
        &before,
        "Do times and admins look right?",
        "Is the old machine off?",
        "sent something in the last 15 minutes",
        "--check",
        "own admin \"setup\" goes",
    ] {
        ran.says(part);
    }
    stored_earlier(&old, &old.current().name, DAY / 24);
    let ran = NewMachine::beside(&old).restore();
    ran.says("doesn't show that it is off");
}

#[test]
fn without_a_yes_nothing_changed() {
    let (old, _) = old_machine();
    for answer in ["", "y", "no", "yes please"] {
        let machine = NewMachine::beside(&old).with_admin("setup", "setup");
        let (before, there) = (all_of(&machine), old.objects());
        old.storage.clear_log();
        let ran = machine.run(
            |_| (),
            move |question| question.contains("Type yes").then(|| answer.to_string()),
        );
        assert_eq!(ran.exit(), Exit::Failure);
        ran.says("Nothing was changed");
        assert_eq!(all_of(&machine), before);
        assert_eq!(old.objects(), there);
        let log = old.storage.log();
        assert!(log.iter().all(|request| request.method == "GET"));
    }
}

#[test]
fn an_older_vam_is_refused_with_the_version() {
    let (old, [bills, _]) = old_machine();
    let run = |own: &str, dev: bool| {
        let build = Build {
            version: own.into(),
            dev,
        };
        let machine = NewMachine::beside(&old);
        machine.run(|command| command.build = build, |_| None)
    };
    let refused = [
        ("0.4.0", "0.4.0-rc.9"),
        ("0.4.0-rc.10", "0.4.0-rc.9"),
        ("1.0.0", "0.9.9"),
    ];
    for (theirs, own) in refused {
        edit_app(&old, &bills, |list| list.vam_version = theirs.into());
        let ran = run(own, false);
        assert_eq!(ran.exit(), Exit::Refused, "{theirs} {own}");
        ran.says(&format!("Install VAM {theirs} or later"));
    }
    edit_app(&old, &bills, |list| list.vam_version = "0.4.0-rc.9".into());
    run("0.4.0-rc.10", false).whole();
    // A development build's number says nothing. The format still counts.
    let list = |list: &mut AppList| list.vam_version = "9.0.0".into();
    edit_app(&old, &bills, list);
    run("0.1.0", true).whole();
    edit_set(&old, |list| {
        list.format = 99;
        list.vam_version = "9.0.0".into();
    });
    let ran = run("0.1.0", true);
    assert_eq!(ran.exit(), Exit::Refused);
    ran.says("9.0.0");
}

#[test]
fn an_error_never_repeats_what_was_typed() {
    let secret = "AGE-SECRET-KEY-1QQQQ-typed-in-the-wrong-place";
    for args in [
        vec![secret.to_string()],
        vec!["--key".to_string(), secret.to_string()],
        vec![format!("--recovery-key={secret}")],
        vec![format!("--{secret}")],
    ] {
        let e = Options::parse(&args).unwrap_err();
        assert!(!e.contains("QQQQ"), "{e}");
    }
    // Typed where the key belongs, or the password.
    let (old, _) = old_machine();
    let machine = NewMachine::beside(&old);
    let typed = secret.to_string();
    let ran = machine.run(
        |_| (),
        move |question| question.contains("Recovery key").then(|| typed.clone()),
    );
    assert_eq!(ran.exit(), Exit::Auth);
    assert!(!ran.text().contains("QQQQ"));
    // And a whole restore shows neither.
    let ran = machine.restore();
    ran.whole();
    let key = crate::copies::test_lab::secret(&old.key);
    assert!(!ran.text().contains(PASSWORD) && !ran.text().contains(&key));
}
