//! People, workspaces, shared apps and agents after a restore (DS-R715 to R720, R726, R727).

use serde_json::json;
use vam_storage::copy_format::SharedApp;

use super::super::test_lab::NewMachine;
use super::super::Exit;
use super::*;
use crate::data_sets::tests::{Logs, SPACE};
use crate::error::OrchestratorError;

const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/helper";

#[test]
fn a_clash_in_the_list_is_refused() {
    let cases: [fn(&mut SetList); 7] = [
        |list| list.people[1].user_id = list.people[0].user_id.clone(),
        |list| list.people[1].username = list.people[0].username.to_uppercase(),
        |list| {
            list.people[0].namespace = Some("same".into());
            list.people[1].namespace = Some("same".into());
        },
        |list| list.people[1].user_id = "operator".into(),
        |list| list.people[1].username = "Operator".into(),
        |list| list.people[1].role = "operator".into(),
        |list| list.people[1].role = "anything".into(),
    ];
    for (at, change) in cases.into_iter().enumerate() {
        let (old, _) = old_machine();
        old.add_user("ben");
        old.good_round();
        edit_set(&old, change);
        let machine = NewMachine::beside(&old);
        let ran = machine.restore();
        assert_eq!(ran.exit(), Exit::Failure, "{at}: {}", ran.text());
        ran.says("The list of people can't be right");
        assert!(all_of(&machine).is_empty());
    }
}

#[test]
fn this_machines_own_admin_goes_and_its_name_is_free() {
    let (old, _) = old_machine();
    let before: String = old.ask("SELECT password_hash FROM users WHERE user_id = 'alice'");
    // Another person here has the name of somebody in the copies.
    let machine = NewMachine::beside(&old).with_admin("setup", "Alice");
    machine.restore().whole().says("own admin \"Alice\" goes");
    let new = machine.started();
    let hash: String = new.ask("SELECT password_hash FROM users WHERE user_id = 'alice'");
    assert_eq!(hash, before);
    let gone = "SELECT count(*) FROM users WHERE user_id = 'setup'";
    assert_eq!(new.ask::<i64>(gone), 0);
    assert_eq!(new.ask::<i64>("SELECT count(*) FROM session_tokens"), 0);
    new.store.create_user("setup", "setup").unwrap();
}

#[test]
fn two_apps_in_one_workspace_share_its_files() {
    let (old, [bills, trips]) = old_machine();
    old.publish_again(&trips, &[("trips.css", b"b{}")]);
    old.good_round();
    let machine = NewMachine::beside(&old);
    machine.restore().whole();
    let new = machine.started();
    let head = new.head();
    for file in ["bills/page.json", "trips/page.json", "trips/trips.css"] {
        assert!(head.contains(&format!("apps/{file}")), "{head:?}");
    }
    // Two lists with one address: the page made later comes back, the other is named.
    edit_app(&old, &bills, |list| list.page.created_at += 100);
    edit_app(&old, &trips, |list| {
        list.page.path = "apps/bills/page.json".into()
    });
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::NotWhole);
    ran.says(&bills).says("was made later at the same address");
    let new = machine.started();
    assert!(new.row(&bills).is_some() && new.row(&trips).is_none());
    assert!(!new.history_path(&trips).exists());
}

/// Puts the workspace of `page` under a shared app of `alice`, with the key of customer `ref`.
fn share(old: &CopiesLab, page: &str, customer: &str) {
    edit_app(old, page, |list| {
        list.workspace.app = Some(SharedApp {
            app_id: "app_1".into(),
            name: "Shop".into(),
            kind: "shared".into(),
            stage: "live".into(),
            owner_user_id: "alice".into(),
            created_at: 5,
            deactivated_at: None,
            retention: Some(json!({ "mode": "keep" })),
        });
        list.workspace.ref_key = Some(crate::app_spaces::ref_key("app_1", customer));
    });
}

#[test]
fn the_same_ref_finds_the_same_workspace() {
    let (old, [bills, trips]) = old_machine();
    share(&old, &bills, "customer-7");
    share(&old, &trips, "customer-7");
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    ran.whole().says("New App keys and limits: Shop");
    let new = machine.started();
    let store = &new.store;
    let find = |customer| store.get_or_create_app_space("alice", "app_1", customer, "", true);
    let (space, made) = find("customer-7").unwrap();
    assert!(!made && space.space_id == SPACE);
    assert!(find("customer-8").unwrap().1);
}

#[test]
fn a_kept_app_stays_kept() {
    for (retention, kept) in [(json!({ "mode": "keep" }), true), (json!(null), false)] {
        let (old, [bills, trips]) = old_machine();
        for page in [&bills, &trips] {
            share(&old, page, "customer-7");
            edit_app(&old, page, |list| {
                let app = list.workspace.app.as_mut().unwrap();
                app.retention = Some(retention.clone()).filter(|r| !r.is_null());
            });
        }
        let machine = NewMachine::beside(&old);
        machine.restore().whole();
        let new = machine.started();
        let stored = "SELECT coalesce(retention_json, '') FROM apps";
        assert_eq!(new.ask::<String>(stored).contains("keep"), kept);
        new.good_round();
        let copied = new.opened(&bills).list.workspace.app.unwrap();
        assert_eq!(copied.retention.is_some(), kept);
    }
}

#[test]
fn company_sharing_stays_off() {
    for on in [true, false] {
        let (old, _) = old_machine();
        old.store.put_node_org_sharing(on).unwrap();
        old.good_round();
        let machine = NewMachine::beside(&old);
        machine.restore().whole();
        assert_eq!(machine.started().store.node_org_sharing().unwrap(), on);
    }
}

#[test]
fn a_restored_workspace_is_not_idle() {
    let (old, _) = old_machine();
    old.sql("UPDATE spaces SET last_active_at = 5, created_at = 5");
    old.good_round();
    let machine = NewMachine::beside(&old);
    machine.restore().whole();
    let new = machine.started();
    let last: i64 = new.ask("SELECT last_active_at FROM spaces");
    assert!(crate::spaces::now() - last < 600);
}

/// A released agent, made the way a publisher does it.
fn install(lab: &CopiesLab) -> Result<(), OrchestratorError> {
    use vam_spec::v1::{agent_spec::InstructionSource, AgentSpec, ResourceId, Version};
    let spec = AgentSpec {
        resource_id: Some(ResourceId { urn: AGENT.into() }),
        display_name: "Helper".into(),
        description: "test".into(),
        role: "tester".into(),
        instruction_source: Some(InstructionSource::SystemInstructions("help".into())),
        allow_any_playbook: true,
        ..AgentSpec::default()
    };
    lab.store.publish_agent_draft_with_owner(&spec, "alice")?;
    let version = Version {
        major: 1,
        ..Version::default()
    };
    lab.store.release_agent(AGENT, &version).map(drop)
}

/// DS-R718: what the copy knows of an agent is no row of the catalog.
#[test]
fn the_same_agent_version_can_be_installed_again() {
    let (old, [bills, trips]) = old_machine();
    edit_app(&old, &trips, |list| list.agent.urn = AGENT.into());
    edit_app(&old, &bills, |list| {
        list.agent.urn = AGENT.into();
        list.agent.display_name = "Helper".into();
        list.agent.image_ref = Some("vam/python:3".into());
        list.agent.vm_size = json!({ "vcpuCount": 2, "memoryMib": 1024 });
        list.agent.user_ids = vec!["alice".into()];
    });
    let machine = NewMachine::beside(&old);
    machine.restore().whole();
    let new = machine.started();
    let known = |user| new.store.restored_agent(&bills, AGENT, user).unwrap();
    let agent = known("alice").unwrap();
    assert_eq!(agent.resource_requirements.unwrap().memory_mib, 1024);
    assert!(agent.image_ref.is_some());
    assert!(known("ben").is_none());
    assert!(new.store.waits_for_its_agent(&bills).unwrap());
    // The next copy still knows it, for another restore.
    new.good_round();
    let copied = new.opened(&bills).list.agent;
    assert_eq!(copied.image_ref.as_deref(), Some("vam/python:3"));
    assert_eq!(copied.vm_size["memoryMib"], 1024);
    // From its first release on only the catalog counts.
    install(&new).unwrap();
    assert!(known("alice").is_none());
    assert!(!new.store.waits_for_its_agent(&bills).unwrap());
}

#[test]
fn a_restricted_agent_stays_restricted() {
    let cases = [
        ("org", "everyone", true),
        ("org", "approval", false),
        ("restricted", "approval", false),
    ];
    for (visibility, mode, all) in cases {
        let (old, [bills, trips]) = old_machine();
        for user in ["ben", "carl"] {
            old.add_user(user);
        }
        old.good_round();
        for page in [&bills, &trips] {
            edit_app(&old, page, |list| {
                list.page.audience = "users".into();
                list.page.audience_user_ids = vec!["ben".into(), "carl".into()];
                list.agent.urn = AGENT.into();
                list.agent.visibility = visibility.into();
                list.agent.access_mode = mode.into();
                list.agent.user_ids = vec!["alice".into(), "ben".into()];
            });
        }
        let machine = NewMachine::beside(&old);
        machine.restore().whole();
        let new = machine.started();
        // Somebody else publishes the agent here again.
        new.store.create_user("maker", "maker").unwrap();
        install(&new).unwrap();
        new.sql("DELETE FROM agent_admins");
        for (user, may) in [("alice", true), ("ben", true), ("carl", all)] {
            let seen = new.store.get_agent_visible(AGENT, user, false);
            assert_eq!(seen.is_ok(), may, "{visibility} {mode} {user}: {seen:?}");
        }
    }
}

/// Also when none of its apps came back.
#[test]
fn the_agent_of_a_lost_app_stays_restricted() {
    let (old, [bills, _]) = old_machine();
    edit_app(&old, &bills, |list| {
        list.agent.urn = AGENT.into();
        list.agent.visibility = "restricted".into();
        list.agent.access_mode = "approval".into();
        list.agent.user_ids = vec!["alice".into()];
    });
    let folder = folder_path(&old, &bills);
    for piece in old.opened(&bills).list.history.pieces {
        old.storage.remove(&format!("{folder}/{}", piece.name));
    }
    let machine = NewMachine::beside(&old);
    assert_eq!(machine.restore().exit(), Exit::NotWhole);
    let new = machine.started();
    assert!(new.row(&bills).is_none());
    new.store.create_user("maker", "maker").unwrap();
    new.store.create_user("ben", "ben").unwrap();
    install(&new).unwrap();
    new.sql("DELETE FROM agent_admins");
    assert!(new.store.get_agent_visible(AGENT, "alice", false).is_ok());
    assert!(new.store.get_agent_visible(AGENT, "ben", false).is_err());
}

/// DS-R717: of two lists that disagree the one written last counts.
#[test]
fn the_newest_list_says_what_an_app_is() {
    for (newest, off) in [(0, true), (1, false)] {
        let (old, pages) = old_machine();
        for (at, page) in pages.iter().enumerate() {
            share(&old, page, "customer-7");
            edit_app(&old, page, |list| {
                let second = if at == newest { "59" } else { "01" };
                list.written_at = format!("2026-12-25T07:00:{second}.000Z");
                let app = list.workspace.app.as_mut().unwrap();
                app.deactivated_at = (at == 0).then_some(99);
                app.stage = ["test", "live"][at].into();
            });
        }
        let machine = NewMachine::beside(&old);
        machine.restore().whole();
        let new = machine.started();
        let is_off: bool = new.ask("SELECT deactivated_at IS NOT NULL FROM apps");
        assert_eq!(is_off, off);
        let stage: String = new.ask("SELECT stage FROM apps");
        assert_eq!(stage, if off { "test" } else { "live" });
    }
}

#[test]
fn the_list_names_everything_missing_and_no_value() {
    let (old, [bills, trips]) = old_machine();
    share(&old, &trips, "customer-7");
    share(&old, &bills, "customer-7");
    edit_app(&old, &bills, |list| {
        list.agent.image_ref = Some("vam/python:3".into());
        list.agent.version = "1.4.0".into();
        list.agent.needs.passwords = vec!["crm-token".into()];
        list.agent.needs.connections = vec!["linear".into()];
    });
    let machine = NewMachine::beside(&old);
    let images = |have: &'static [&'static str]| {
        move |command: &mut super::super::Command<'_>| {
            command.images = Some(have.iter().map(|name| name.to_string()).collect());
        }
    };
    let check = machine.run(
        |command| {
            command.options.check = true;
            images(&["vam/python:3"])(command);
        },
        |_| None,
    );
    check.whole().says("Would need a hand here");
    assert!(!check.text().contains("Machine image"));
    let ran = machine.run(images(&[]), |_| None);
    ran.whole();
    for part in [
        "Install again to chat: urn:vam:agent:test 1.0.0, urn:vam:agent:test 1.4.0",
        "Passwords: crm-token",
        "Connections: linear",
        "Machine image: vam/python:3",
        "New App keys and limits: Shop",
        "The operator's own password isn't in the copies",
    ] {
        ran.says(part);
    }
    // The scrambled password of a person is a value too.
    assert!(!ran.text().contains("scrambled"));
}

// ---- the admin key -----------------------------------------------------------------------------

fn keys(new: &CopiesLab) -> i64 {
    new.ask("SELECT count(*) FROM api_keys")
}

fn shown_key(ran: &super::super::test_lab::Ran) -> Option<String> {
    let text = ran.text();
    let (_, key) = text.split_once("Admin key: vam_sk_")?;
    key.split_whitespace().next().map(str::to_string)
}

#[test]
fn a_cut_before_the_key_is_shown_makes_a_new_one() {
    for step in [
        Step::Switched,
        Step::Finished,
        Step::NoteDone,
        Step::KeyShown,
    ] {
        let (old, _) = old_machine();
        let machine = NewMachine::beside(&old);
        cut_at(&machine, step);
        // VAM may have been started in between.
        let ran = machine.restore();
        ran.whole().says("Back: 2 apps");
        assert!(shown_key(&ran).is_some());
        assert_eq!(machine.restore().exit(), Exit::Refused);
        assert_eq!(keys(&machine.started()), 1, "{step:?}");
    }
    // One that was shown and stored counts, and isn't shown again.
    let (old, _) = old_machine();
    let machine = NewMachine::beside(&old);
    cut_at(&machine, Step::KeyStored);
    let ran = machine.restore();
    assert!(shown_key(&ran).is_none());
    assert_eq!(keys(&machine.started()), 1);
}

#[test]
fn the_key_of_node_init_stays() {
    let (old, _) = old_machine();
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    {
        let store = crate::workflow::SqliteWorkflowStore::open(machine.root.join("vam.db"));
        let store = store.unwrap();
        store.initialize_api_keys_schema().unwrap();
        let key = crate::keys::mint_api_key_secret();
        crate::api::bootstrap_api_key_if_empty(&store, Some(key)).unwrap();
    }
    let ran = machine.restore();
    ran.whole()
        .says("the one that `vam node init` made here stays");
    assert!(shown_key(&ran).is_none());
    assert_eq!(keys(&machine.started()), 1);
}

// ---- what is written down ----------------------------------------------------------------------

#[test]
fn the_audit_record_is_part_of_the_switch() {
    let (old, [bills, _]) = old_machine();
    let last = old.copy(&bills).confirmed.unwrap().pieces.pop().unwrap();
    old.storage
        .remove(&format!("{}/{}", folder_path(&old, &bills), last.name));
    for step in [Step::KeyForced, Step::Switched] {
        let machine = NewMachine::beside(&old);
        cut_at(&machine, step);
        let facts = machine.machine().read_database(|conn| {
            let sql = "SELECT group_concat(audit) FROM node_restores";
            conn.query_row(sql, [], |r| r.get::<_, Option<String>>(0))
        });
        let facts = facts.unwrap().flatten();
        assert_eq!(facts.is_some(), step == Step::Switched);
        let Some(facts) = facts else { continue };
        let facts: serde_json::Value = serde_json::from_str(&facts).unwrap();
        assert_eq!(
            facts,
            json!({
                "set": old.current().name, "apps": 2, "people": 1,
                "notWhole": [{ "pageId": bills, "version": 1 }],
            })
        );
        // The next start of VAM writes the record, and only one.
        let new = machine.started();
        for _ in 0..2 {
            crate::copies::restored::audit_what_is_owed(&new.store).unwrap();
            assert_eq!(new.audit("vam.v1.node.restored").len(), 1);
        }
    }
}

#[test]
fn logs_hold_no_secret_and_no_data() {
    let (old, [bills, _]) = old_machine();
    old.sql("UPDATE pages SET title = 'mark-title'");
    old.save(&bills, &[("mark-file", b"mark-data")]);
    old.good_round();
    let code = old.key.check_code().to_hex();
    let marks = [
        "mark-title",
        "mark-file",
        "mark-data",
        "scrambled",
        crate::copies::test_lab::PASSWORD,
        "AGE-SECRET-KEY-",
        "vam_sk_",
        &code,
    ]
    .map(str::to_string);
    let logs = Logs::default();
    let mut halts = String::new();
    logs.during(|| {
        let machine = NewMachine::beside(&old);
        for fault in [
            Fault::Answer(500, "<b>mark-data</b>".into()),
            Fault::Answer(404, "NoSuchKey".into()),
            Fault::Silence,
        ] {
            old.storage.before(move |r| {
                let piece = !r.key.is_empty() && !r.key.ends_with("list");
                piece.then(|| fault.clone())
            });
            let ran = machine.run(
                |_| (),
                |question| question.contains("the rest").then(|| "no".into()),
            );
            old.storage.no_hook();
            halts.push_str(&ran.done.unwrap_err().text);
        }
        machine.restore().whole();
        crate::copies::restored::audit_what_is_owed(&machine.started().store).unwrap();
    });
    let said = logs.text() + &halts;
    assert!(said.len() > 100);
    for mark in &marks {
        assert!(!said.contains(mark.as_str()), "{mark}");
    }
}

/// DS-R617: `operator` isn't in the list of people, and its apps come back all the same, as this
/// machine's `operator`'s.
#[test]
fn the_operators_apps_come_back_to_the_operator() {
    let (old, [bills, trips]) = old_machine();
    for table in ["spaces", "pages", "data_sets"] {
        old.sql(&format!("UPDATE {table} SET owner_user_id = 'operator'"));
    }
    old.good_round();
    share(&old, &bills, "c1");
    let machine = NewMachine::beside(&old);
    machine
        .restore()
        .whole()
        .says("The old machine's operator owned 2 apps. This machine's operator owns them.")
        .says("bills  operator");
    let new = machine.started();
    for page in [&bills, &trips] {
        let owner = format!("SELECT owner_user_id FROM pages WHERE page_id = '{page}'");
        assert_eq!(new.ask::<String>(&owner), "operator");
    }
    let spaces = "SELECT count(*) FROM spaces WHERE owner_user_id = 'operator'";
    assert_eq!(new.ask::<i64>(spaces), 1);
    // The copies made afterwards hold them, and they come back once more.
    new.good_round();
    new.assert_copied(&bills);
    new.assert_copied(&trips);
    let third = NewMachine::beside(&new);
    third.restore().whole().says("operator owned 2 apps");
}

/// Only `operator`: any other owner that the list doesn't name stays out.
#[test]
fn an_app_of_another_built_in_user_stays_out() {
    let (old, [bills, trips]) = old_machine();
    edit_app(&old, &bills, |list| {
        list.page.owner_user_id = "local".into()
    });
    edit_app(&old, &trips, |list| {
        list.page.owner_user_id = "marketplace:acme".into()
    });
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::NotWhole);
    ran.says("its owner isn't in the list of people");
    assert!(!ran.text().contains("operator owned"));
}
