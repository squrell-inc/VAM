//! A restored machine holds what the source held, field by field (DS-R709, R716).

use std::collections::BTreeMap;

use super::super::test_lab::NewMachine;
use super::*;
use crate::copies::test_lab::secret;
use crate::data_sets::tests::SPACE;

/// The tables that come back, which of their rows do, and the columns that a restore sets anew.
const BACK: [(&str, &str, &[&str]); 9] = [
    (
        "users",
        "user_id NOT IN ('operator', 'local') AND user_id NOT LIKE 'marketplace:%'",
        &[],
    ),
    (
        "spaces",
        "space_id IN (SELECT space_id FROM pages)",
        // Not in the copies. The last use is now, so that no clean-up takes it as idle.
        &["agent_urn", "created_via", "created_at", "last_active_at"],
    ),
    // The agent of an App is the one of the newest list. Its limits and passwords aren't in the
    // copies.
    (
        "apps",
        "app_id IN (SELECT app_id FROM spaces s JOIN pages p ON p.space_id = s.space_id)",
        &[
            "agent_urn",
            "agent_version",
            "limit_policy_id",
            "secret_bindings_json",
            "quotas_json",
        ],
    ),
    ("space_create_keys", "1", &[]),
    // The copies hold the old name of an app's size only (AH-R306).
    ("pages", "1", &["seq", "cols", "rows"]),
    (
        "page_versions",
        "version = (SELECT current_version FROM pages p WHERE p.page_id = page_versions.page_id)",
        // The run that published it isn't there, and the list of its files is made anew: the test
        // compares the files.
        &[
            "manifest_hash",
            "run_id",
            "call_id",
            "source_manifest",
            "clean_report",
        ],
    ),
    ("page_audience_users", "1", &["added_at"]),
    // A restored app's change number is the time of the restore (team-apps TA-R54).
    ("data_sets", "1", &["state_since", "change_no"]),
    ("node_sharing_settings", "1", &["updated_at"]),
];

/// Tables with rows on the old machine or the new one that don't come back, and why.
const NOT_BACK: [&str; 17] = [
    // Passwords don't come back. The two of the copies are made anew.
    "host_secrets",
    // A start of VAM writes these itself.
    "models",
    "receipt_effects_marker",
    "thread_tool_use_since",
    "notification_migrations",
    "node_marketplaces",
    // What was deleted, and is in no copy.
    "data_removals",
    // An app's activity list is in no copy.
    "app_events",
    // What a machine still has to clean up on its own disk.
    "cleanup_items",
    // The new machine has copies of its own: `assert_copied`.
    "node_copies_settings",
    "data_copy_sets",
    "data_copies",
    // What only a restored machine has.
    "node_restores",
    "restored_agents",
    "agent_access_policy",
    "agent_access",
    "api_keys",
];

/// Every row that a copy brings back, column by column as the database has them, so that a new
/// table or column fails here until somebody decides.
fn rows(lab: &CopiesLab) -> BTreeMap<String, Vec<String>> {
    let conn = lab.store.connection.lock().unwrap();
    let texts = |sql: &str| -> Vec<String> {
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let tables =
        texts("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'");
    let unknown = |table: &&String| {
        let known = NOT_BACK.contains(&table.as_str()) || BACK.iter().any(|t| t.0 == **table);
        !known && !texts(&format!("SELECT 'row' FROM {table} LIMIT 1")).is_empty()
    };
    let unknown: Vec<_> = tables.iter().filter(unknown).collect();
    assert!(unknown.is_empty(), "these tables have rows: {unknown:?}");
    let of_table = |(table, which, anew): (&str, &str, &[&str])| {
        let columns = texts(&format!("SELECT name FROM pragma_table_info('{table}')"));
        for column in anew {
            assert!(columns.iter().any(|c| c == column), "{table}: {column}");
        }
        let columns: Vec<String> = columns
            .into_iter()
            .filter(|column| !anew.contains(&column.as_str()))
            .map(|column| format!("'{column}=' || quote({column})"))
            .collect();
        let all = columns.join(" || ', ' || ");
        let rows = texts(&format!(
            "SELECT {all} FROM {table} WHERE {which} ORDER BY 1"
        ));
        (table.to_string(), rows)
    };
    BACK.into_iter().map(of_table).collect()
}

/// The published files of an app. The order of the list isn't part of it.
fn published(lab: &CopiesLab, page: &str) -> Vec<vam_storage::ManifestFile> {
    let hash: String = lab.ask(&format!(
        "SELECT manifest_hash FROM page_versions v JOIN pages p USING (page_id)
         WHERE page_id = '{page}' AND version = p.current_version"
    ));
    let list = crate::page_publish::load_manifest(&lab.layout, SPACE, &hash).unwrap();
    let mut files = list.files;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

fn assert_same_data(old: &CopiesLab, new: &CopiesLab, page: &str) {
    let (mut old, mut new) = (old.history(page), new.history(page));
    let versions = old.versions().unwrap();
    assert_eq!(new.versions().unwrap(), versions);
    assert_eq!(new.sums().unwrap(), old.sums().unwrap());
    for version in versions {
        let (_, files) = old.files(version.number).unwrap();
        assert_eq!(new.files(version.number).unwrap().1, files);
        for file in files {
            let read = |history: &mut vam_storage::HistoryFile| {
                history
                    .read_file(version.number, &file.path, u64::MAX)
                    .unwrap()
            };
            assert_eq!(read(&mut old), read(&mut new));
        }
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn bytes(&mut self) -> Vec<u8> {
        let most = [10, 5_000, 200_000][self.below(3) as usize];
        let len = self.below(most);
        (0..len).map(|_| self.below(256) as u8).collect()
    }
}

/// Random apps of random people, saved and copied in turns, one of them deleted.
#[test]
fn a_restored_machine_equals_the_source() {
    for seed in 1..=8u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let old = CopiesLab::with_copies();
        old.sql("UPDATE users SET role = 'org_admin' WHERE user_id = 'alice'");
        for (n, name) in ["ben", "carl", "dora"].iter().enumerate() {
            old.add_user(name);
            let gone = if n == 2 { "77" } else { "NULL" };
            old.sql(&format!(
                "UPDATE users SET display_name = 'Dr. {name}', deactivated_at = {gone}
                 WHERE user_id = '{name}'"
            ));
        }
        let mut pages = Vec::new();
        for n in 0..2 + random.below(3) {
            let data = random.bytes();
            let page = old.app(&format!("app{n}"), &[("a.db", &data)]);
            if random.below(2) == 0 {
                old.sql(&format!(
                    "INSERT INTO page_audience_users (page_id, user_id, added_at, level, approver)
                     VALUES ('{page}', 'ben', 1, 'use', {});
                     UPDATE pages SET audience = 'users', size = 'm', refresh_note = 'daily'
                     WHERE page_id = '{page}'",
                    n % 2
                ));
            }
            pages.push(page);
        }
        for _ in 0..random.below(12) {
            let page = &pages[random.below(pages.len() as u64) as usize];
            let (one, two) = (random.bytes(), random.bytes());
            old.save(page, &[("a.db", &one), ("deep/er/b.json", &two)]);
            match random.below(4) {
                0 => old.good_round(),
                1 => old.publish_again(page, &[("more.css", b"x{}")]),
                _ => {}
            }
        }
        let one = &pages[0];
        old.save(one, &[("other.db", b"without the first file")]);
        if seed % 2 == 0 {
            // A shared App with the key of a customer, switched off in some.
            let off = if seed % 4 == 0 { "99" } else { "NULL" };
            let key = crate::app_spaces::ref_key("app_1", "customer-7");
            old.sql(&format!(
                "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, retention_json,
                    created_at, deactivated_at, stage)
                 VALUES ('app_1', 'alice', 'Shop', 'shared', 'urn:vam:agent:test',
                    '{{\"mode\":\"keep\"}}', 5, {off}, 'live');
                 UPDATE spaces SET app_id = 'app_1' WHERE space_id = '{SPACE}';
                 INSERT INTO space_create_keys (owner_user_id, idempotency_key, space_id)
                 VALUES ('alice', '{key}', '{SPACE}')"
            ));
        }
        if seed % 3 == 0 {
            let changer = crate::page_data::Changer::new(&old.store, &old.layout);
            let page = old.store.get_page_any_owner(one).unwrap().unwrap();
            changer.go_back(&page, 1, "alice").unwrap();
        }
        if seed % 3 == 1 {
            let late = crate::data_sets::now_ms() + 40 * 24 * 3600 * 1000;
            old.history(one).thin(late, u64::MAX).unwrap();
        }
        let gone = pages.pop().unwrap();
        old.good_round();
        old.delete(&gone, RemovalKind::App);
        old.good_round();

        let machine = NewMachine::beside(&old).with_admin("setup", "setup");
        machine.restore().whole();
        let new = machine.started();
        let was = rows(&old);
        let mut differs = String::new();
        for (table, now) in rows(&new) {
            if now != was[&table] {
                differs += &format!("{table}\n  was {:?}\n  now {now:?}\n", was[&table]);
            }
        }
        assert!(differs.is_empty(), "seed {seed}: {differs}");
        for page in &pages {
            assert_same_data(&old, &new, page);
            // The time of the restore in seconds, one up at each start since (TA-R54).
            assert!(new.store.change_no(page).unwrap() > 1_700_000_000);
            assert_eq!(published(&new, page), published(&old, page));
        }
        assert!(new.row(&gone).is_none());
        assert_eq!(secret(&new.key), secret(&old.key));
        new.good_round();
        for page in &pages {
            new.assert_copied(page);
        }
    }
}

/// One flipped bit in any block of any piece is never called whole.
#[test]
fn one_wrong_block_is_never_whole() {
    let (old, [bills, _]) = old_machine();
    let objects = old.objects();
    let inside = format!("{}/", folder_path(&old, &bills));
    let mut tried = 0;
    for (name, object) in objects.iter().filter(|(name, _)| name.starts_with(&inside)) {
        for part in 0..12 {
            let at = object.bytes.len() * part / 12;
            old.storage.change(name, |object| object.bytes[at] ^= 0x10);
            let ran = NewMachine::beside(&old).run(|c| c.options.check = true, |_| None);
            assert_eq!(ran.exit(), super::super::Exit::NotWhole, "{name} {at}");
            old.storage
                .place(name, &object.bytes, object.list_id.as_deref());
            tried += 1;
        }
    }
    assert!(tried >= 36);
    NewMachine::beside(&old).restore().whole();
}
