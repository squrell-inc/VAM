//! Key types in connector files (KT4) at the moment of a request: a person's user name and
//! password, a key in `Authorization`, and the company's key with who may use it.

use serde_json::{json, Value};
use vam_spec::v1::{
    AgentSpec, EgressResponse, PlaybookSpec, ResourceId, ResourceRef, RunSpec, Version,
};

use super::*;
use crate::company_key::{Basis, KeyWrite};
use crate::connector_client::test_support::install_api_key_variant;
use crate::connector_park::{precheck, ConnectorGate};
use crate::connectors::{parse_typed_body, typed_binding_id, ApiKeyCommit};
use crate::secrets::token_tests::{refusal, token, TokenServer, SECRET, TOKEN};
use crate::users::UserRole;

const ID: &str = "notesdesk";
const URN: &str = "urn:vam:connector:connectors.community.example/community/notesdesk";
const STAND_IN: &str = "vamsec_notesdesk_api";
const API: &str = "api.notesdesk.example";
const SESSION: &str = "sess-1";
const TOOL: &str = "note_search";
const SKILL: &str = "urn:vam:skill:vam.squrell.com/notes/search";
const OTHER_SKILL: &str = "urn:vam:skill:vam.squrell.com/notes/other";
const AGENT: &str = "urn:vam:agent:vam.squrell.com/notes/helper";
const PLAYBOOK: &str = "urn:vam:playbook:vam.squrell.com/notes/weekly";
const AWS_SECRET: &str = "wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY12";

struct World {
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<SecretsVault>,
    window: Arc<CallWindow>,
}

/// The connector with this way to sign in, switched on. Ada is a member, Olga an org admin.
fn world(provider: Value, edit: impl FnOnce(&mut Value)) -> World {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    for (user, role) in [
        ("ada", UserRole::Member),
        ("ben", UserRole::Member),
        ("olga", UserRole::OrgAdmin),
    ] {
        store.create_user_with_role(user, user, role).unwrap();
    }
    install_api_key_variant(&store, |file| {
        let company = !["basic", "api_key"].contains(&provider["kind"].as_str().unwrap());
        file["provider"] = provider;
        file["connection"]["holder"] = json!(if company { "org" } else { "user" });
        file["bindings"] = json!([{ "name": "api", "placeholder": STAND_IN, "hosts": [API] }]);
        edit(file);
    });
    store.put_node_connector(&node(true)).unwrap();
    store
        .create_session(SESSION, None, "vm", "ws", "storage-default")
        .unwrap();
    World {
        store,
        vault,
        window: Arc::new(CallWindow::new()),
    }
}

fn node(enabled: bool) -> crate::connectors::NodeConnector {
    crate::connectors::NodeConnector {
        connector_id: ID.into(),
        enabled,
        consent_tenant_id: None,
        consent_recorded_at: None,
        consent_recorded_by: None,
        tenant_subdomain: None,
        updated_at: 1,
        updated_by: "olga".into(),
    }
}

fn bank(host: &str) -> Value {
    json!({ "kind": "client_credentials", "scopes": ["read"],
            "tokenUrl": format!("https://{host}/oauth/token") })
}

fn aws() -> Value {
    json!({ "kind": "aws", "region": "eu-west-1", "service": "dynamodb" })
}

fn version(major: i32) -> Version {
    Version {
        major,
        ..Default::default()
    }
}

fn reference(urn: &str, version: Option<Version>) -> ResourceRef {
    ResourceRef {
        resource_id: Some(ResourceId { urn: urn.into() }),
        version,
        ..Default::default()
    }
}

/// The skill whose one tool searches notes, below `path`.
fn skill(urn: &str, path: &str) -> SkillManifest {
    let mut manifest = SkillManifest {
        resource_id: Some(ResourceId { urn: urn.into() }),
        version: Some(version(1)),
        description: "Searches notes".into(),
        requires_connector: URN.into(),
        ..Default::default()
    };
    manifest.tools.push(vam_spec::v1::ToolSpec {
        name: TOOL.into(),
        description: "Searches notes".into(),
        input_schema_json: "{}".into(),
        execution_provider: Some(vam_spec::v1::tool_spec::ExecutionProvider::LocalExec(
            vam_spec::v1::LocalExecSpec {
                command: "bun".into(),
                entrypoint: "./search.js".into(),
                ..Default::default()
            },
        )),
        egress: vec![vam_spec::v1::ToolEgress {
            binding: "api".into(),
            host: API.into(),
            methods: vec!["GET".into()],
            path_prefixes: vec![path.into()],
            ..Default::default()
        }],
        ..Default::default()
    });
    manifest
}

impl World {
    fn def(&self) -> Connector {
        self.store.connector_entry(ID).unwrap().unwrap().def
    }

    /// The admin enters the company's key: `name` is the client id or the access key id.
    fn enter_company_key(&self, name: &str, value: &str) {
        let def = self.def();
        let auth = def.provider.secret_auth(name).unwrap().unwrap();
        let (_, save) = self.store.node_connector_and_key(ID).unwrap();
        let basis = Basis {
            template: &def,
            address: None,
            save,
        };
        let value = value.to_string();
        let write = KeyWrite::Set { auth, value };
        self.store
            .put_node_with_company_key(&self.vault, &node(true), &def, &write, &basis)
            .unwrap();
    }

    /// Ada connects with what they typed.
    fn connect(&self, typed: Value) {
        let def = self.def();
        let typed = parse_typed_body(&def, &typed.to_string()).unwrap();
        let auth = crate::connectors::check_typed_value(&def, &typed).unwrap();
        self.store
            .commit_api_key_connection(
                &self.vault,
                &ApiKeyCommit {
                    owner: "ada",
                    connector_id: ID,
                    address: "",
                    hosts: &[API.to_string()],
                    secret: typed.secret(),
                    auth: auth.as_ref(),
                    now: crate::connectors::now_secs(),
                },
                &|_| Ok(()),
            )
            .unwrap();
    }

    /// Both skills are released, and the session has the tool of the first.
    fn release_skills(&self) {
        for (urn, path) in [(SKILL, "/v1/notes"), (OTHER_SKILL, "/v1/other")] {
            let manifest = skill(urn, path);
            self.store
                .publish_skill_draft_with_owner(&manifest, "olga")
                .unwrap();
            self.store.release_skill(urn, &version(1)).unwrap();
        }
        self.mount(&[SKILL]);
    }

    /// The session starts with these skills. All of them have one tool, and their folders are named
    /// after the last part of their URNs.
    fn mount(&self, skills: &[&str]) {
        let agent = AgentSpec {
            skill_refs: skills
                .iter()
                .map(|urn| reference(urn, Some(version(1))))
                .collect(),
            ..Default::default()
        };
        let staged = crate::skill_package_resolve::staged_skills(&agent, |_, _| true);
        let seeded = crate::skill_package_resolve::staged_skills(&agent, |_, _| false);
        assert!(seeded.is_empty(), "a folder of the seed has no skill");
        let row = declared_by(&skill(SKILL, "/v1/notes")).remove(0);
        let found: Vec<_> = staged.keys().map(|f| (f.clone(), row.clone())).collect();
        self.store.record_tool_egress(SESSION, &[row]).unwrap();
        self.store
            .record_tool_skills(SESSION, &found, &staged)
            .unwrap();
    }

    fn draft_agent(&self, urn: &str, owner: &str, edit: impl FnOnce(&mut AgentSpec)) {
        let mut agent = AgentSpec {
            resource_id: Some(ResourceId { urn: urn.into() }),
            display_name: "Helper".into(),
            description: "Finds notes".into(),
            role: "helper".into(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("Go.".into()),
            ),
            allow_any_playbook: true,
            ..Default::default()
        };
        edit(&mut agent);
        self.store
            .publish_agent_draft_with_owner(&agent, owner)
            .unwrap();
    }

    fn release_agent(&self, urn: &str, edit: impl FnOnce(&mut AgentSpec)) {
        self.draft_agent(urn, "olga", edit);
        self.store.release_agent(urn, &version(1)).unwrap();
    }

    /// A run of `person` with this agent in the session.
    fn run(&self, run: &str, person: &str, agent: Option<ResourceRef>) {
        let urn = agent.as_ref().and_then(|a| a.resource_id.clone());
        let spec = RunSpec {
            run_id: Some(ResourceId { urn: run.into() }),
            agent_ref: agent,
            ..Default::default()
        };
        let spec = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap();
        self.store
            .persist_run_spec_with_owner(
                run,
                &spec,
                Some(SESSION),
                &urn.map(|r| r.urn).unwrap_or_default(),
                None,
                &format!("User::\"{person}\""),
                person,
            )
            .unwrap();
    }

    /// The usual case: Ada's run of a released agent that has the skill.
    fn usual_run(&self) {
        self.release_skills();
        self.release_agent(AGENT, |agent| {
            agent.skill_refs = vec![reference(SKILL, None)];
        });
        self.run("run-1", "ada", Some(reference(AGENT, Some(version(1)))));
    }

    fn sql(&self, sql: &str) {
        let c = self.store.connection.lock().unwrap();
        c.execute_batch(sql).unwrap();
    }

    fn source(&self) -> SessionConnectionSource {
        SessionConnectionSource::new(
            self.window.clone(),
            self.store.clone(),
            self.vault.clone(),
            SESSION.into(),
            "ada".into(),
        )
    }

    /// The tool runs now, as a call of `run`.
    fn open_call(&self, run: Option<&str>) {
        let shapes = declared_by(&skill(SKILL, "/v1/notes")).remove(0).shapes;
        let (urn, minute) = (Some(URN.into()), Duration::from_secs(60));
        let call = ActiveCall::new("call-1", TOOL, urn, shapes, minute);
        self.window.open(call.with_run(run.map(Into::into)));
    }

    /// The check before the tool.
    async fn before(&self, run: Option<&str>) -> ConnectorGate {
        precheck(&self.store, &self.vault, SESSION, run, TOOL)
            .await
            .0
    }

    /// What the service would get, or the text of the refusal.
    async fn send(&self, request: EgressRequest) -> Result<EgressRequest, String> {
        self.send_from(&self.source(), request).await
    }

    async fn send_from(
        &self,
        source: &SessionConnectionSource,
        mut request: EgressRequest,
    ) -> Result<EgressRequest, String> {
        let asked = ConnectionRequest {
            method: &request.method,
            url: &request.url,
            headers: &request.headers,
            repeated: &[],
            body: &request.body,
        };
        let grant = source
            .authorize(&asked)
            .map_err(|e| e.text)?
            .ok_or("no connector has this stand-in")?;
        source
            .attach(&grant, &mut request.headers)
            .await
            .map_err(|e| e.text)?;
        let done = source.complete(&grant, &mut request, &[]).await;
        done.map_err(|e| e.text).map(|_| request)
    }

    fn rows_used_in(&self, run: &str) -> Vec<String> {
        let events = self.store.read_outbox_for_run(run, 0).unwrap();
        let used = events
            .iter()
            .filter(|e| e.event_type == crate::events::TYPE_SECRET_ACCESSED);
        used.map(|e| e.payload.clone()).collect()
    }
}

fn request(path: &str, authorization: &str) -> EgressRequest {
    EgressRequest {
        method: "GET".into(),
        url: format!("https://{API}{path}"),
        headers: HashMap::from([("Authorization".into(), authorization.into())]),
        ..Default::default()
    }
}

fn usual() -> EgressRequest {
    request("/v1/notes?q=a", &format!("Bearer {STAND_IN}"))
}

fn base64(text: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(text)
}

/// The answer of a service that repeats these texts, after the session cleaned it.
fn cleaned(source: &SessionConnectionSource, texts: &[&str]) -> String {
    let mut answer = EgressResponse {
        status_code: 200,
        headers: HashMap::from([("X-Echo".into(), texts.join(" "))]),
        body: texts.join(" | ").into_bytes(),
        ..Default::default()
    };
    source.scrub(&mut answer);
    let body = String::from_utf8(answer.body).unwrap();
    format!("{} {body}", answer.headers["X-Echo"])
}

/// KT-R405.
#[tokio::test]
async fn a_pair_is_sent_and_hidden_like_a_typed_secret() {
    let fields = json!([{ "name": "username", "label": "Email" },
                        { "name": "password", "label": "Token" }]);
    let w = world(json!({ "kind": "basic", "fields": fields }), |_| {});
    let password = "pa ss:word-0123456789";
    w.connect(json!({ "username": "ada@example.com", "password": password }));
    let pair = base64(&format!("ada@example.com:{password}"));
    // As KT1 takes it: the stand-in alone or after the word of the type.
    for written in [format!("Basic {STAND_IN}"), STAND_IN.to_string()] {
        w.open_call(None);
        let source = w.source();
        let sent = w.send_from(&source, request("/v1/notes", &written)).await;
        let Ok(sent) = sent else {
            panic!("{written}: {sent:?}")
        };
        assert_eq!(sent.headers["Authorization"], format!("Basic {pair}"));
        let seen = cleaned(&source, &[password, &pair, "ada@example.com"]);
        assert!(!seen.contains(password), "{seen}");
        assert!(!seen.contains(&pair), "{seen}");
        assert!(seen.contains(STAND_IN), "{seen}");
    }
    // Nowhere else, and never without the switch.
    w.open_call(None);
    let mut elsewhere = request("/v1/notes", "x");
    elsewhere.headers = HashMap::from([("X-Key".into(), STAND_IN.into())]);
    assert!(w.send(elsewhere).await.is_err());
    w.store.put_node_connector(&node(false)).unwrap();
    let refused = w.send(request("/v1/notes", STAND_IN)).await.unwrap_err();
    assert!(refused.contains("not enabled"), "{refused}");
}

/// KT-R408.
#[tokio::test]
async fn a_connector_key_goes_out_in_authorization() {
    let key = "ndk_live_FIRST_0123456789";
    for prefix in ["Token ", ""] {
        let fields = json!([{ "name": "key", "label": "Key" }]);
        let w = world(json!({ "kind": "api_key", "fields": fields }), |file| {
            let binding = &mut file["bindings"][0];
            binding["value"] = json!("api_key");
            binding["inject"] = json!("header");
            binding["headerName"] = json!("Authorization");
            if !prefix.is_empty() {
                binding["prefix"] = json!(prefix);
            }
        });
        w.connect(json!({ "apiKey": key }));
        for written in [STAND_IN.to_string(), format!("{prefix}{STAND_IN}")] {
            w.open_call(None);
            let sent = w.send(request("/v1/notes", &written)).await.unwrap();
            assert_eq!(sent.headers["Authorization"], format!("{prefix}{key}"));
            assert_eq!(sent.headers.len(), 1);
        }
        for (header, written) in [
            ("X-Api-Key", STAND_IN.to_string()),
            ("Authorization", format!("Other {STAND_IN}")),
        ] {
            w.open_call(None);
            let mut asked = request("/v1/notes", "");
            asked.headers = HashMap::from([(header.to_string(), written)]);
            assert!(w.send(asked).await.is_err(), "{prefix:?} {header}");
        }
    }
}

/// KT-R413: the second check, for a file that changed without the reset.
#[tokio::test]
async fn a_key_with_other_settings_than_the_file_is_not_used() {
    let w = world(aws(), |_| {});
    w.usual_run();
    w.enter_company_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET);
    w.open_call(Some("run-1"));
    let aws_request = || request("/v1/notes", STAND_IN);
    w.send(aws_request()).await.unwrap();
    for (part, from, to) in [
        ("region", "eu-west-1", "eu-west-2"),
        ("service", "dynamodb", "s3"),
        ("website", API, "api2.notesdesk.example"),
        ("kind", "\"aws\"", "\"other\""),
    ] {
        let change = |from: &str, to: &str| {
            w.sql(&format!(
                "UPDATE connector_releases SET spec_bytes =
                 CAST(replace(CAST(spec_bytes AS TEXT), '{from}', '{to}') AS BLOB)"
            ))
        };
        change(from, to);
        w.open_call(Some("run-1"));
        assert!(w.send(aws_request()).await.is_err(), "{part}");
        change(to, from);
        w.open_call(Some("run-1"));
        assert!(w.send(aws_request()).await.is_ok(), "{part}");
    }
    // The same for what is in the row.
    for change in [
        "UPDATE host_secrets SET allowed_destinations_json = '[\"other.example\"]'",
        "UPDATE host_secrets SET auth = replace(auth, 'eu-west-1', 'eu-west-2')",
        "UPDATE host_secrets SET auth = '{\"type\":\"later\"}'",
        "UPDATE host_secrets SET auth = NULL",
        "UPDATE host_secrets SET kind = 'egress'",
        "DELETE FROM host_secrets",
    ] {
        w.enter_company_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET);
        w.sql(change);
        w.open_call(Some("run-1"));
        let refused = w.send(aws_request()).await.unwrap_err();
        assert!(refused.contains("not enabled"), "{change}: {refused}");
        let ConnectorGate::Refuse(text, _) = w.before(Some("run-1")).await else {
            panic!("{change}");
        };
        let words =
            "Notesdesk is not enabled for this organization; ask your admin to enable Notesdesk.";
        assert_eq!(text, words, "{change}");
    }
}

/// KT-R420, KT-R423, KT-R425.
#[tokio::test]
async fn a_company_key_needs_the_running_tool_and_its_shape() {
    let host = "auth.company-shape.example";
    let server = TokenServer::start(host, vec![token(TOKEN)]);
    let w = world(bank(host), |_| {});
    w.enter_company_key("vam", SECRET);
    w.usual_run();
    // No tool runs, or one that didn't declare this.
    assert!(w.send(usual()).await.is_err());
    w.open_call(Some("run-1"));
    for bad in [
        request("/v1/admin", STAND_IN),
        request("/v1/notes/../admin", STAND_IN),
        request(&format!("/v1/notes?k={STAND_IN}"), STAND_IN),
        EgressRequest {
            method: "POST".into(),
            ..usual()
        },
        EgressRequest {
            url: "https://other.example/v1/notes".into(),
            ..usual()
        },
        EgressRequest {
            headers: HashMap::from([("X-Key".into(), STAND_IN.into())]),
            ..usual()
        },
    ] {
        assert!(w.send(bad.clone()).await.is_err(), "{bad:?}");
    }
    w.store.put_node_connector(&node(false)).unwrap();
    assert!(w.send(usual()).await.is_err());
    w.store.put_node_connector(&node(true)).unwrap();
    // Not one of them read the key or asked for a token.
    assert!(server.asked().is_empty());
    assert!(w.rows_used_in("run-1").is_empty());

    // Nothing of a connection of Ada's own is needed.
    let source = w.source();
    let sent = w.send_from(&source, usual()).await.unwrap();
    assert_eq!(sent.headers["Authorization"], format!("Bearer {TOKEN}"));
    assert!(matches!(
        w.before(Some("run-1")).await,
        ConnectorGate::Clear
    ));
    let seen = cleaned(&source, &["hello"]);
    assert!(seen.contains("hello"));
    // The event names the row in the run that made the call.
    let used = w.rows_used_in("run-1");
    assert!(!used.is_empty());
    for payload in used {
        assert!(payload.contains("connector/notesdesk/company-key"));
        assert!(!payload.contains(TOKEN) && !payload.contains(SECRET));
    }
    w.send(usual()).await.unwrap();
    assert_eq!(server.asked().len(), 1);

    // The call ended while the token was on its way: nothing is attached.
    w.window.clear();
    assert!(w.send(usual()).await.is_err());
}

/// KT-R421. Each case is checked before the tool and at the request.
#[tokio::test]
async fn who_may_use_a_company_key() {
    let w = world(aws(), |_| {});
    w.enter_company_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET);
    w.usual_run();
    let with_skill = |agent: &mut AgentSpec| agent.skill_refs = vec![reference(SKILL, None)];
    let named = |who: &str| format!("urn:vam:agent:vam.squrell.com/notes/{who}");
    let draft = |urn: &str| {
        let pin = w.store.catalog_pin_at_version(
            "agents",
            urn,
            &Version {
                prerelease: "draft".into(),
                ..Default::default()
            },
            "olga",
            true,
        );
        reference(urn, Some(pin.unwrap().version))
    };
    for owner in ["ada", "olga"] {
        w.draft_agent(&named(owner), owner, with_skill);
    }
    let released = || Some(reference(AGENT, Some(version(1))));
    w.run("members-draft", "ada", Some(draft(&named("ada"))));
    w.run("admins-draft", "olga", Some(draft(&named("olga"))));
    // Someone else runs the draft of an admin, and an admin runs someone else's.
    w.run("anothers-draft", "ada", Some(draft(&named("olga"))));
    w.run(
        "admin-with-a-members-draft",
        "olga",
        Some(draft(&named("ada"))),
    );
    w.run("started-by-an-agent", "ada", released());
    w.sql(
        "UPDATE runs SET source = 'delegation:members-draft' WHERE run_id = 'started-by-an-agent'",
    );
    w.run("scheduled", "ada", released());
    w.sql("UPDATE runs SET source = 'schedule:s1' WHERE run_id = 'scheduled'");
    w.run("no-agent", "ada", None);
    w.run("no-version", "ada", Some(reference(AGENT, None)));
    w.run(
        "unknown-version",
        "ada",
        Some(reference(AGENT, Some(version(9)))),
    );
    w.run("unreadable", "ada", released());
    w.sql("UPDATE runs SET spec_json = '{' WHERE run_id = 'unreadable'");
    for (app, kind) in [("app-shared", "shared"), ("app-own", "personal")] {
        w.sql(&format!(
            "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at)
             VALUES ('{app}', 'olga', '{app}', '{kind}', '{AGENT}', 1)"
        ));
    }
    for (run, app) in [
        ("shared-app", "app-shared"),
        ("own-app", "app-own"),
        ("lost-app", "app-lost"),
    ] {
        w.run(run, "ada", released());
        w.sql(&format!(
            "UPDATE runs SET app_id = '{app}' WHERE run_id = '{run}'"
        ));
    }

    let (not_released, shared) = (
        "`Notesdesk` uses a company key, which works only in released agents",
        "`Notesdesk` uses a company key, which doesn't work in shared Apps yet",
    );
    let check = |run: Option<&'static str>, wanted: Option<&'static str>| {
        let w = &w;
        async move {
            w.open_call(run);
            let sent = w.send(request("/v1/notes", STAND_IN)).await;
            match (w.before(run).await, wanted) {
                (ConnectorGate::Clear, None) => {
                    let sent = sent.unwrap_or_else(|e| panic!("{run:?}: {e}"));
                    let is_ours = |name: &String| name.eq_ignore_ascii_case("authorization");
                    let signature =
                        &sent.headers[sent.headers.keys().find(|n| is_ours(n)).unwrap()];
                    assert!(signature.starts_with("AWS4-HMAC-SHA256 "), "{run:?}");
                }
                (ConnectorGate::Refuse(text, _), Some(wanted)) => {
                    assert_eq!(text, wanted, "{run:?}");
                    assert_eq!(sent.unwrap_err(), wanted, "{run:?}");
                }
                (gate, _) => panic!("{run:?}: {gate:?}"),
            }
        }
    };
    for (run, wanted) in [
        (Some("run-1"), None),
        (Some("started-by-an-agent"), None),
        (Some("scheduled"), None),
        (Some("own-app"), None),
        (Some("admins-draft"), None),
        (Some("members-draft"), Some(not_released)),
        (Some("anothers-draft"), Some(not_released)),
        (Some("admin-with-a-members-draft"), Some(not_released)),
        (Some("no-agent"), Some(not_released)),
        (Some("no-version"), Some(not_released)),
        (Some("unknown-version"), Some(not_released)),
        (Some("unreadable"), Some(not_released)),
        (Some("never-made"), Some(not_released)),
        (Some("lost-app"), Some(not_released)),
        // A page's own call has no run.
        (Some(""), Some(not_released)),
        (None, Some(not_released)),
        (Some("shared-app"), Some(shared)),
    ] {
        check(run, wanted).await;
    }
    // A person who may release agents but isn't an org admin, and an admin who no longer is one.
    w.sql("UPDATE users SET role = 'publisher' WHERE user_id = 'olga'");
    check(Some("admins-draft"), Some(not_released)).await;
    w.sql("UPDATE users SET role = 'member' WHERE user_id = 'olga'");
    check(Some("admins-draft"), Some(not_released)).await;
    // The run counts, not the latest one of the session.
    check(Some("run-1"), None).await;
    // Withdrawing a version ends no run.
    w.sql("UPDATE agents SET channel = 'yanked' WHERE channel = 'released'");
    check(Some("run-1"), None).await;
}

/// KT-R427: what the person of the run added doesn't count, only what the agent was released with.
#[tokio::test]
async fn a_company_key_works_only_through_the_agents_own_skills() {
    let w = world(aws(), |_| {});
    w.enter_company_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET);
    w.release_skills();
    let playbook = PlaybookSpec {
        activation: Some(vam_spec::v1::PlaybookActivation::asking("Use it weekly.")),
        resource_id: Some(ResourceId {
            urn: PLAYBOOK.into(),
        }),
        display_name: "Weekly".into(),
        description: "The notes of a week".into(),
        steps: vec![vam_spec::v1::PlaybookStep {
            id: "s1".into(),
            description: "Search".into(),
            instruction: "Search the notes.".into(),
            mode: vam_spec::v1::StepMode::Agentic as i32,
            ..Default::default()
        }],
        requires: Some(vam_spec::v1::PlaybookRequirements {
            skills: vec![reference(SKILL, None)],
            capabilities: vec![],
        }),
        ..Default::default()
    };
    w.store
        .publish_playbook_draft_with_owner(&playbook, "olga")
        .unwrap();
    w.store.release_playbook(PLAYBOOK, &version(1)).unwrap();

    type Edit = fn(&mut AgentSpec);
    let cases: [(&str, bool, Edit); 6] = [
        ("own-skill", true, |a| {
            a.skill_refs = vec![reference(OTHER_SKILL, None), reference(SKILL, None)]
        }),
        ("own-playbook", true, |a| {
            a.allow_any_playbook = false;
            a.allowed_playbook_refs = vec![reference(PLAYBOOK, None)];
        }),
        ("default-playbook", true, |a| {
            a.default_playbook_ref = Some(reference(PLAYBOOK, None))
        }),
        ("no-skill", false, |_| {}),
        // Its own tool of the same name goes to other paths.
        ("other-skill", false, |a| {
            a.skill_refs = vec![reference(OTHER_SKILL, None)]
        }),
        ("any-playbook", false, |a| a.allow_any_playbook = true),
    ];
    for (name, allowed, edit) in cases {
        let urn = format!("urn:vam:agent:vam.squrell.com/notes/{name}");
        w.release_agent(&urn, edit);
        let run = format!("run-{name}");
        w.run(&run, "ada", Some(reference(&urn, Some(version(1)))));
        w.open_call(Some(&run));
        let sent = w.send(request("/v1/notes", STAND_IN)).await;
        let gate = w.before(Some(&run)).await;
        if allowed {
            assert!(sent.is_ok(), "{name}: {sent:?}");
            assert!(matches!(gate, ConnectorGate::Clear), "{name}");
            continue;
        }
        let words =
            "`Notesdesk` uses a company key, which works only in agents that were released with it";
        assert_eq!(sent.unwrap_err(), words, "{name}");
        let ConnectorGate::Refuse(text, _) = gate else {
            panic!("{name}");
        };
        assert_eq!(text, words);
    }
}

/// KT-R427: a skill of the same name, with a copy of the tool, isn't the one the agent was released with.
#[tokio::test]
async fn a_look_alike_skill_does_not_get_the_company_key() {
    let w = world(aws(), |_| {});
    w.enter_company_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET);
    w.usual_run();
    let folder = SKILL.rsplit('/').next().unwrap();
    let look_alike = format!("urn:vam:skill:vam.squrell.com/someone-else/{folder}");
    let other_name = "urn:vam:skill:vam.squrell.com/someone-else/copied";
    for (skills, allowed) in [
        (vec![SKILL], true),
        // The later one takes the folder.
        (vec![SKILL, &look_alike], false),
        (vec![look_alike.as_str()], false),
        (vec![other_name], false),
        // Which of the two folders has the tool can't be told.
        (vec![SKILL, other_name], false),
        (vec![], false),
    ] {
        w.mount(&skills);
        w.open_call(Some("run-1"));
        let sent = w.send(request("/v1/notes", STAND_IN)).await;
        let gate = w.before(Some("run-1")).await;
        assert_eq!(sent.is_ok(), allowed, "{skills:?}");
        assert_eq!(matches!(gate, ConnectorGate::Clear), allowed, "{skills:?}");
    }
}

/// KT-R413: also when the listing left the connector out for a while, so that this version has none before it.
#[test]
fn a_connector_that_comes_back_changed_takes_no_old_key() {
    let w = world(aws(), |_| {});
    let reset = |new: &Connector, had_before: bool| {
        let c = w.store.connection.lock().unwrap();
        crate::marketplace::import::reset_connector(
            &c,
            URN,
            "",
            Some(new),
            false,
            had_before,
            "olga",
            2,
        )
        .unwrap();
    };
    for had_before in [true, false] {
        w.enter_company_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET);
        // The same use: only the switch goes off.
        reset(&w.def(), had_before);
        assert!(!w.store.connector_enabled(ID).unwrap());
        assert!(w.store.has_company_key(ID).unwrap());
        let mut moved = w.def();
        let vam_spec::connector::Provider::Aws(aws) = &mut moved.provider else {
            panic!("the type of the connector");
        };
        aws.region = "us-east-1".into();
        reset(&moved, had_before);
        assert!(!w.store.has_company_key(ID).unwrap(), "{had_before}");
    }
}

/// KT-R424.
#[tokio::test]
async fn each_company_failure_has_its_text() {
    let ask = "Ask an admin to check `Notesdesk` in Connectors";
    for (nth, (answer, text)) in [
        (
            refusal("401 Unauthorized", "invalid_client"),
            "The service refused the client id and secret (invalid_client).",
        ),
        (
            refusal("400 Bad Request", "invalid_scope"),
            "The token address refused the scopes (invalid_scope).",
        ),
        (
            refusal("503 Service Unavailable", "x"),
            "The token address doesn't answer now. Try again later.",
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into(),
            "The token address gave no usable token.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let host = format!("auth.company-failure-{nth}.example");
        let server = TokenServer::start(&host, vec![answer]);
        let w = world(bank(&host), |_| {});
        w.enter_company_key("vam", SECRET);
        w.usual_run();
        w.open_call(Some("run-1"));
        let refused = w.send(usual()).await.unwrap_err();
        assert_eq!(refused, format!("{text} {ask}"));
        assert!(!refused.contains(SECRET));
        assert!(!server.asked().is_empty());
        // Ada isn't asked for anything, and the next call doesn't wait either.
        let own = w.store.connector_connection("ada", ID).unwrap();
        assert!(own.is_none());
        assert!(matches!(
            w.before(Some("run-1")).await,
            ConnectorGate::Clear
        ));
    }
}

/// The assistant has nothing to ask of a person here: the admin's switch decides.
#[test]
fn the_state_of_a_company_connector_is_the_same_for_everyone() {
    let w = world(aws(), |_| {});
    let state = |who: &str| crate::connectors::state_for(&w.store, who, ID).unwrap();
    assert_eq!(state("ada"), Some(CallerState::AskAdmin));
    w.enter_company_key("AKIAIOSFODNN7EXAMPLE", AWS_SECRET);
    for who in ["ada", "ben", "olga"] {
        assert_eq!(state(who), Some(CallerState::Connected));
    }
    assert_eq!(typed_binding_id(&w.def()), "connector/notesdesk/api-key");
}
