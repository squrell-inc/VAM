//! What can be seen without the recovery key, and what is never copied (DS-R611 to R613, R643,
//! R646).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use secrecy::ExposeSecret as _;
use vam_e2e::copies_read;
use vam_e2e::object_storage::Fault;
use vam_storage::copy_format::{valid_name, RecoveryKey};

use super::super::round::Ended;
use super::super::test_lab::{holds, secret, tree, CopiesLab, PASSWORD, PASSWORD_NAME};
use super::ran;
use crate::data_sets::removals::RemovalKind::App;
use crate::data_sets::tests::{Files, SPACE};

const DATA: &str = "mark-in-the-data";
const TITLE: &str = "Mark in the title";
const FILE: &str = "mark-in-a-file-name";
const PERSON: &str = "mark-of-a-person";
const NAME: &str = "mark-app";

/// A node with a mark in everything that is copied. The marks in the passwords are
/// `scrambled-<person>` and the storage password.
fn marked() -> (CopiesLab, String) {
    let lab = CopiesLab::with_copies();
    lab.add_user(PERSON);
    let page = lab.app(NAME, &[(FILE, DATA.as_bytes())]);
    lab.sql(&format!("UPDATE pages SET title = '{TITLE}'"));
    (lab, page)
}

fn all_marks(lab: &CopiesLab, page: &str) -> Vec<String> {
    let mut marks: Vec<String> = [DATA, TITLE, FILE, PERSON, NAME, PASSWORD, "alice", SPACE]
        .map(str::to_string)
        .into();
    marks.push(page.to_string());
    marks.push(lab.key.check_code().to_hex());
    marks.push(secret(&lab.key));
    marks
}

/// On the storage, and in the folder where locked files wait, whatever moment a kill comes at.
#[test]
fn every_file_on_the_storage_is_locked() {
    let (lab, page) = marked();
    let marks = all_marks(&lab, &page);
    let work = lab.sender.work_dir();
    let waiting = Arc::new(Mutex::new(Vec::new()));
    let (found, dir) = (waiting.clone(), work.clone());
    lab.storage.before(move |r| {
        if r.method == "PUT" {
            found.lock().unwrap().extend(tree(&dir));
        }
        None
    });
    lab.good_round();
    lab.save(&page, &[(FILE, b"mark-in-the-data, again")]);
    lab.good_round();
    lab.storage.no_hook();

    let waited = std::mem::take(&mut *waiting.lock().unwrap());
    assert!(waited.len() >= 3, "nothing ever waited in {work:?}");
    assert!(tree(&work).is_empty());
    let stored = lab.objects();
    assert!(stored.len() >= 5);
    let stored = stored.into_iter().map(|(name, o)| (name.into(), o.bytes));
    for (name, bytes) in waited.into_iter().chain(stored) {
        assert!(bytes.starts_with(b"age-encryption.org/v1\n"), "{name:?}");
        for mark in &marks {
            assert!(!holds(&bytes, mark), "{mark} in {name:?}");
        }
    }
    // With the key all of it is there.
    let opened = lab.opened(&page);
    assert_eq!(opened.list.page.title, TITLE);
    for mark in [DATA, TITLE, FILE, PERSON, NAME, "scrambled-alice"] {
        assert!(lab.storage_holds(mark), "{mark}");
    }
    // The storage password and the check code are in none, locked or not.
    for mark in [PASSWORD.to_string(), lab.key.check_code().to_hex()] {
        assert!(!lab.storage_holds(&mark));
    }
}

/// The words of a recovery key for 32 bytes, as `age` writes them (Bech32).
fn as_key(bytes: &[u8]) -> Option<RecoveryKey> {
    const LETTERS: &[u8] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
    fn sum(values: impl Iterator<Item = u8>) -> u32 {
        const MORE: [u32; 5] = [
            0x3b6a_57b2,
            0x2650_8e6d,
            0x1ea1_19fa,
            0x3d42_33dd,
            0x2a14_62b3,
        ];
        values.fold(1, |sum, value| {
            let top = sum >> 25;
            let next = (sum & 0x01ff_ffff) << 5 ^ u32::from(value);
            let on = (0..5).filter(|bit| top >> bit & 1 == 1);
            on.fold(next, |next, bit| next ^ MORE[bit])
        })
    }
    let bytes: &[u8; 32] = bytes.try_into().ok()?;
    let name = b"age-secret-key-";
    let (mut fives, mut held, mut bits) = (Vec::new(), 0u32, 0);
    for byte in bytes {
        held = held << 8 | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            fives.push((held >> bits & 31) as u8);
        }
    }
    if bits > 0 {
        fives.push((held << (5 - bits) & 31) as u8);
    }
    let head = name.iter().map(|c| c >> 5);
    let head = head.chain([0]).chain(name.iter().map(|c| c & 31));
    let end = sum(head.chain(fives.iter().copied()).chain([0; 6])) ^ 1;
    fives.extend((0..6).map(|at| (end >> (5 * (5 - at)) & 31) as u8));
    let words = fives.iter().map(|five| LETTERS[usize::from(*five)] as char);
    let text = String::from_utf8_lossy(name).into_owned() + "1" + &words.collect::<String>();
    RecoveryKey::parse(&text.to_ascii_uppercase())
}

/// Every 32 bytes that something on the machine writes out in hex.
fn in_hex(bytes: &[u8]) -> BTreeSet<[u8; 32]> {
    let mut found = BTreeSet::new();
    for run in bytes.split(|b| !b.is_ascii_hexdigit()) {
        for at in 0..run.len().saturating_sub(63) {
            let text = std::str::from_utf8(&run[at..at + 64]).unwrap();
            found.extend(vam_storage::copy_format::unhex::<32>(text));
        }
    }
    found
}

/// Someone with the whole disk, the settings and VAM's own key for its passwords (DS-R612).
#[test]
fn nothing_on_the_machine_opens_a_copy() {
    // The key maker itself is right.
    let known = [7; 32];
    let text = secret(&as_key(&known).unwrap());
    assert!(text.starts_with("AGE-SECRET-KEY-1"));

    let (mut lab, page) = marked();
    lab.good_round();
    lab.new_key();
    lab.good_round();
    lab.sql("PRAGMA wal_checkpoint(TRUNCATE)");

    let mut keys: BTreeSet<[u8; 32]> = BTreeSet::from([[0; 32]]);
    let mut texts: Vec<Vec<u8>> = tree(lab.root.path()).into_values().collect();
    assert!(texts.len() > 5);
    let public = lab.key.lock_key();
    let password = lab
        .vault
        .copies_password(PASSWORD_NAME, "127.0.0.1")
        .unwrap();
    texts.push(password.expose_secret().as_bytes().to_vec());
    let code = lab.vault.copies_check_code(&public).unwrap().to_hex();
    keys.extend(vam_storage::copy_format::unhex::<32>(&code));
    texts.push(code.into_bytes());
    texts.push(lab.view().to_string().into_bytes());
    let key = secret(&lab.key);
    for text in &texts {
        assert!(!holds(text, &key) && !holds(text, &key.to_ascii_lowercase()));
        assert!(!holds(text, "AGE-SECRET-KEY-") && !holds(text, "age-secret-key-"));
        keys.extend(in_hex(text));
    }
    assert!(keys.len() > 10, "{}", keys.len());
    let objects = lab.objects();
    for bytes in keys {
        let Some(key) = as_key(&bytes) else { continue };
        assert_ne!(key.lock_key().to_string(), public.to_string());
        assert_eq!(copies_read::unlocked(&objects, &key).len(), 0);
    }
    assert!(lab.open().apps.contains_key(&page));
}

/// DS-R613: also in every request, those that fail included.
#[test]
fn names_and_headers_say_nothing() {
    let (lab, page) = marked();
    lab.storage.clear_log();
    lab.good_round();
    lab.save(&page, &[(FILE, b"2")]);
    lab.publish_again(&page, &[("page.blocks", b"new")]);
    lab.good_round();
    lab.delete(&page, App);
    lab.good_round();
    let marks = all_marks(&lab, &page);
    let folder = format!("{}/", super::super::test_lab::FOLDER);
    for request in lab.storage.log() {
        let prefix = request.query.get("prefix").cloned().unwrap_or_default();
        for name in [&request.key, &prefix] {
            let rest = name.strip_prefix(&folder).unwrap_or(name);
            for part in rest.split('/').filter(|part| !part.is_empty()) {
                let fixed = ["list", "taken-over"].contains(&part);
                assert!(fixed || valid_name(part), "{name}");
            }
        }
        let known = [
            "accept",
            "content-length",
            "content-md5",
            "host",
            "if-match",
            "if-none-match",
            "range",
            "transfer-encoding",
            "x-amz-meta-vam-list",
        ];
        for (header, value) in &request.headers {
            assert!(known.contains(&header.as_str()), "{header}: {value}");
        }
        let id = request.headers.get("x-amz-meta-vam-list");
        assert!(id.is_none_or(|id| valid_name(id)));
        let rest = format!("{:?} {:?} {}", request.query, request.headers, request.key);
        for mark in &marks {
            assert!(!rest.contains(mark.as_str()), "{mark} in {rest}");
        }
    }
}

const LOG_TO: &str = "VAM_TEST_COPIES_LOG";

/// Runs in a process of its own, because only one that has one log can say what is in it.
#[test]
fn logs_and_errors_hold_no_secret() {
    if let Some(file) = std::env::var_os(LOG_TO) {
        return good_and_bad_rounds(std::path::Path::new(&file));
    }
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let name = "copies::tests::secrecy::logs_and_errors_hold_no_secret";
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(LOG_TO, &log)
        .output()
        .unwrap();
    let mut said = String::from_utf8_lossy(&run.stdout).into_owned();
    said += &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{said}");
    let marks = std::fs::read_to_string(log.with_extension("marks")).unwrap();
    said += &std::fs::read_to_string(&log).unwrap();
    assert!(said.contains("copies"), "nothing was logged");
    let marks: Vec<&str> = marks.lines().collect();
    assert!(marks.len() > 10);
    for mark in marks {
        if let Some(line) = said.lines().find(|line| line.contains(mark)) {
            panic!("{mark} in the log: {}", &line[..line.len().min(400)]);
        }
    }
}

fn good_and_bad_rounds(log: &std::path::Path) {
    let file = std::fs::File::create(log).unwrap();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(Arc::new(file))
        .init();
    let (lab, page) = marked();
    let mut said = String::new();
    let mut note = |ended: Ended| said += &format!("{ended:?}\n");
    note(lab.round());
    let faults: [fn() -> Fault; 6] = [
        || Fault::Answer(403, "SignatureDoesNotMatch".into()),
        || Fault::Answer(500, format!("<b>{DATA}</b>")),
        || Fault::Silence,
        || Fault::Redirect("https://example.com/other?X-Amz-Signature=abc".into()),
        || Fault::ChangedByte,
        || Fault::DoneButSilent,
    ];
    for fault in faults {
        for on in ["PUT", "HEAD", "GET", "DELETE"] {
            lab.save(&page, &[(FILE, format!("{DATA} {on}").as_bytes())]);
            lab.storage.before(move |r| (r.method == on).then(fault));
            note(lab.round());
            lab.storage.no_hook();
            let change = lab.change();
            lab.storage.before(move |r| (r.method == on).then(fault));
            if let Err(e) = lab.try_put(&change) {
                println!("{e:?}");
            }
            lab.storage.no_hook();
        }
    }
    std::fs::write(lab.history_path(&page), DATA).unwrap();
    note(lab.round());
    std::fs::write(lab.sender.work_dir().join("x"), b"").ok();
    lab.delete(&page, App);
    note(lab.round());
    note(lab.round());
    said += &lab.view()["problems"].to_string();
    said += &lab.view()["lastError"].to_string();
    // What the errors say is searched with the log.
    println!("{said}");

    let mut marks = all_marks(&lab, &page);
    // The page id is what a line may name.
    marks.retain(|mark| *mark != page && mark != "alice" && mark != SPACE);
    marks.extend(
        [
            "scrambled-alice",
            "X-Amz-Signature",
            "X-Amz-Credential",
            "AK123",
        ]
        .map(Into::into),
    );
    marks.push("AGE-SECRET-KEY-".into());
    marks.push("127.0.0.1/".into());
    std::fs::write(log.with_extension("marks"), marks.join("\n")).unwrap();
}

/// Puts a row full of marks for this app and its owner into every other table of the database, and
/// marks into other files of the workspace. None of them is in the copies (DS-R646).
#[test]
fn only_the_named_things_are_in_the_copies() {
    const OUT: &str = "mark-of-what-stays";
    let (lab, page) = marked();
    // An older publish, and files of the workspace outside the app.
    lab.publish_again(
        &page,
        &[("page.blocks", format!("{OUT}-old-publish").as_bytes())],
    );
    lab.publish_again(&page, &[("page.blocks", b"today's")]);
    lab.app("second", &[("d", b"d")]);
    let mut head = Files::new();
    let private = format!("{OUT}-workspace-file").into_bytes();
    for path in [
        "notes.txt",
        "chats/log.txt",
        &format!("apps/{NAME}/draft.txt"),
    ] {
        head.insert(path.to_string(), (private.clone(), 0o100_644));
    }
    lab.set_head(&head);
    lab.good_round();

    // Tables whose rows are copied, or steer the copies.
    let copied = [
        "users",
        "pages",
        "page_versions",
        "page_audience_users",
        "spaces",
        "space_create_keys",
        "apps",
        "data_sets",
        "data_removals",
        "data_copies",
        "data_copy_sets",
        "node_restores",
        "restored_agents",
        "node_copies_settings",
        "node_sharing_settings",
    ];
    let mut filled = BTreeSet::new();
    {
        let conn = lab.store.connection.lock().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON")
            .unwrap();
        let names = "SELECT name FROM sqlite_master
                     WHERE type = 'table' AND name NOT LIKE 'sqlite_%'";
        let mut stmt = conn.prepare(names).unwrap();
        let tables = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        let tables: Vec<String> = tables.map(Result::unwrap).collect();
        for table in tables.iter().filter(|t| !copied.contains(&t.as_str())) {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let columns =
                stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?)));
            let columns: Vec<_> = columns.unwrap().map(Result::unwrap).collect();
            let value = |(name, kind): &(String, String)| match name.as_str() {
                "page_id" => format!("'{page}'"),
                "space_id" => format!("'{SPACE}'"),
                name if name.contains("user_id") => "'alice'".into(),
                "agent_urn" => "'urn:vam:agent:test'".into(),
                name if name.ends_with("_json") => format!("'\"{OUT}-{table}-{name}\"'"),
                name if kind.eq_ignore_ascii_case("integer") => (name.len() + 1000).to_string(),
                name => format!("'{OUT}-{table}-{name}'"),
            };
            let names: Vec<&str> = columns.iter().map(|(name, _)| name.as_str()).collect();
            let values: Vec<String> = columns.iter().map(value).collect();
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                names.join(", "),
                values.join(", ")
            );
            if conn.execute(&sql, []).is_ok() {
                filled.insert(table.clone());
            }
        }
        conn.execute_batch("PRAGMA ignore_check_constraints = OFF")
            .unwrap();
    }
    for named in [
        "threads",
        "runs",
        "mcp_connections",
        "connector_connections",
        "host_secrets",
        "api_keys",
        "page_reads",
        "pins",
        "page_app_calls",
        "app_values",
        "app_told",
        "app_events",
    ] {
        assert!(filled.contains(named), "{named} got no row: {filled:?}");
    }
    lab.save(&page, &[(FILE, b"later")]);
    lab.add_user("later");
    ran(&lab);
    lab.assert_copied(&page);
    let there = copies_read::unlocked(&lab.objects(), &lab.key);
    assert_eq!(there.len(), lab.objects().len());
    for (name, bytes) in there {
        if let Some(at) = bytes.windows(OUT.len()).position(|w| w == OUT.as_bytes()) {
            let text = String::from_utf8_lossy(&bytes[at..bytes.len().min(at + 80)]);
            panic!("{text} in {name}");
        }
    }
}
