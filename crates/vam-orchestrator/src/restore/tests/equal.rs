//! A restored machine holds what the source held, field by field (DS-R709, R716).

use std::collections::BTreeMap;

use super::super::test_lab::NewMachine;
use super::*;
use crate::copies::test_lab::secret;

/// Every row that a copy brings back, without what a restore sets anew.
fn rows(lab: &CopiesLab) -> BTreeMap<&'static str, Vec<String>> {
    let tables = [
        (
            "users",
            "user_id, username, tenant_id, created_at, password_hash, password_updated_at, role,
             deactivated_at, namespace, display_name FROM users
             WHERE user_id NOT IN ('operator', 'local') AND user_id NOT LIKE 'marketplace:%'",
        ),
        (
            "spaces",
            "space_id, app_id, owner_user_id, label FROM spaces
             WHERE space_id IN (SELECT space_id FROM pages)",
        ),
        (
            "apps",
            "app_id, owner_user_id, name, kind, retention_json, created_at, deactivated_at, stage
             FROM apps",
        ),
        (
            "keys",
            "owner_user_id, idempotency_key, space_id FROM space_create_keys",
        ),
        (
            "pages",
            "page_id, owner_user_id, space_id, path, kind, title, size, refresh_note, agent_urn,
             agent_version, current_version, created_at, updated_at, template_scope, audience
             FROM pages",
        ),
        (
            "versions",
            "v.page_id, version, bytes_total, asset_count, v.created_at
             FROM page_versions v JOIN pages p ON p.page_id = v.page_id
                 AND p.current_version = v.version",
        ),
        ("audience", "page_id, user_id FROM page_audience_users"),
        (
            "register",
            "page_id, owner_user_id, space_id, folder, created_at FROM data_sets",
        ),
    ];
    let conn = lab.store.connection.lock().unwrap();
    let read = |sql: &str| {
        let mut stmt = conn
            .prepare(&format!("SELECT {sql} ORDER BY 1, 2"))
            .unwrap();
        let columns = stmt.column_count();
        let rows = stmt.query_map([], |r| {
            let all = (0..columns).map(|at| r.get::<_, rusqlite::types::Value>(at));
            Ok(format!("{:?}", all.collect::<rusqlite::Result<Vec<_>>>()?))
        });
        rows.unwrap().map(Result::unwrap).collect()
    };
    tables.map(|(name, sql)| (name, read(sql))).into()
}

/// The published files of an app. The order of the list isn't part of it.
fn published(lab: &CopiesLab, page: &str) -> Vec<vam_storage::ManifestFile> {
    let hash: String = lab.ask(&format!(
        "SELECT manifest_hash FROM page_versions v JOIN pages p USING (page_id)
         WHERE page_id = '{page}' AND version = p.current_version"
    ));
    let space = crate::data_sets::tests::SPACE;
    let list = crate::page_publish::load_manifest(&lab.layout, space, &hash).unwrap();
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
                    "INSERT INTO page_audience_users (page_id, user_id, added_at)
                     VALUES ('{page}', 'ben', 1);
                     UPDATE pages SET audience = 'users', size = 'm', refresh_note = 'daily'
                     WHERE page_id = '{page}'"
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
        let gone = pages.pop().unwrap();
        old.good_round();
        old.delete(&gone, RemovalKind::App);
        old.good_round();

        let machine = NewMachine::beside(&old).with_admin("setup", "setup");
        machine.restore().whole();
        let new = machine.started();
        let was = rows(&old);
        for (table, now) in rows(&new) {
            assert_eq!(now, was[table], "{table}, seed {seed}");
        }
        for page in &pages {
            assert_same_data(&old, &new, page);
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
