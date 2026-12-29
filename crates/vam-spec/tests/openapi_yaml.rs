//! `docs/api/openapi.yaml` is embedded in vamd and served at `/openapi.yaml`.
//! A YAML slip would ship silently, so parse it and check its shape.

use std::path::PathBuf;

fn load() -> serde_yaml::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/openapi.yaml");
    let text = std::fs::read_to_string(path).unwrap();
    serde_yaml::from_str(&text).unwrap()
}

#[test]
fn openapi_parses_as_yaml_with_the_inbox_contract() {
    let doc = load();
    assert!(doc["openapi"].as_str().unwrap().starts_with("3.1"));
    let paths = &doc["paths"];
    for p in ["/v1/runs", "/v1/runs/{urn}/messages", "/v1/runs/{urn}/stop"] {
        assert!(paths[p].is_mapping(), "missing path {p}");
    }
    let schemas = &doc["components"]["schemas"];
    for s in [
        "InboxReceipt",
        "SendRunMessageRequest",
        "SendRunMessageResponse",
        "StopRunResponse",
        "DiscardedMessage",
    ] {
        assert!(schemas[s].is_mapping(), "missing schema {s}");
    }
    assert!(schemas["RunSpec"]["properties"]["inboxMode"].is_mapping());
    assert!(schemas["CreateRunResponse"]["properties"]["inbox"].is_mapping());
}

#[test]
fn openapi_has_the_self_service_password_change() {
    let doc = load();
    let post = &doc["paths"]["/v1/me/password"]["post"];
    assert!(post.is_mapping(), "missing POST /v1/me/password");
    for code in ["200", "400", "401", "403", "429"] {
        assert!(
            post["responses"][code].is_mapping(),
            "missing response {code}"
        );
    }
    assert!(post["responses"]["429"]["headers"]["Retry-After"].is_mapping());
    assert!(post["responses"]["429"]["headers"]["X-VAM-Rate-Limited-Reason"].is_mapping());
    let schemas = &doc["components"]["schemas"];
    for s in ["ChangeMyPasswordRequest", "ChangeMyPasswordResponse"] {
        assert!(schemas[s].is_mapping(), "missing schema {s}");
    }
    let updated = &schemas["ChangeMyPasswordResponse"]["properties"]["passwordUpdatedAt"];
    assert_eq!(updated["type"].as_str(), Some("string"));
    assert_eq!(updated["format"].as_str(), Some("int64"));
}

#[test]
fn openapi_lists_skills_with_paging_and_include_drafts() {
    let doc = load();
    let get = &doc["paths"]["/v1/skills"]["get"];
    assert!(get.is_mapping(), "missing GET /v1/skills");
    let params = get["parameters"].as_sequence().expect("parameters");
    let has = |needle: &str| {
        params.iter().any(|p| {
            p["$ref"].as_str().is_some_and(|r| r.ends_with(needle))
                || p["name"].as_str() == Some(needle)
        })
    };
    for p in ["PageSize", "PageToken", "includeDrafts"] {
        assert!(has(p), "missing parameter {p}");
    }
    for code in ["200", "400", "403"] {
        assert!(
            get["responses"][code].is_mapping(),
            "missing response {code}"
        );
    }
    let schemas = &doc["components"]["schemas"];
    assert!(schemas["ListSkillsResponse"]["properties"]["pagination"].is_mapping());
    assert!(schemas["SkillRecord"]["properties"]["source"].is_mapping());
}

#[test]
fn openapi_has_generated_ids_and_case_insensitive_login_names() {
    let doc = load();
    let create = &doc["paths"]["/v1/users"]["post"];
    for code in ["400", "403", "409"] {
        assert!(
            create["responses"][code].is_mapping(),
            "missing response {code}"
        );
    }
    let text = create["description"].as_str().unwrap();
    for needle in ["generates", "254", "ignoring"] {
        assert!(text.contains(needle), "create description lacks {needle}");
    }
    let schemas = &doc["components"]["schemas"];
    let user_id = &schemas["CreateUserRequest"]["properties"]["userId"];
    assert_eq!(user_id["deprecated"].as_bool(), Some(true));
    assert!(user_id["description"].as_str().unwrap().contains("empty"));
    let username = &schemas["CreateUserRequest"]["properties"]["username"];
    assert_eq!(username["maxLength"].as_u64(), Some(254));
    let account_id = schemas["UserAccount"]["properties"]["userId"]["description"]
        .as_str()
        .unwrap();
    assert!(account_id.contains("generated"), "{account_id}");
    assert!(
        schemas["LoginRequest"]["properties"]["username"]["description"]
            .as_str()
            .unwrap()
            .contains("ignoring letter case")
    );
    for p in ["/v1/users/{id}/keys", "/v1/users/{id}/keys/{key_id}"] {
        let verb = if p.ends_with("{key_id}") {
            "delete"
        } else {
            "get"
        };
        let d = doc["paths"][p][verb]["description"].as_str().unwrap();
        assert!(d.contains("login name"), "{p} lacks login name text");
    }
    let ns = schemas["GetMeResponse"]["properties"]["defaultNamespace"]["description"]
        .as_str()
        .unwrap();
    assert!(ns.contains("`+tag`"), "{ns}");
    for needle in ["no other user", "kept across renames", "Never `default`"] {
        assert!(ns.contains(needle), "defaultNamespace lacks {needle}: {ns}");
    }
    let account_ns = &schemas["UserAccount"]["properties"]["namespace"];
    assert_eq!(account_ns["readOnly"].as_bool(), Some(true));
    assert!(account_ns["description"]
        .as_str()
        .unwrap()
        .contains("defaultNamespace"));
}

#[test]
fn every_local_ref_resolves() {
    fn walk(v: &serde_yaml::Value, doc: &serde_yaml::Value, bad: &mut Vec<String>) {
        match v {
            serde_yaml::Value::Mapping(m) => {
                for (k, val) in m {
                    if k.as_str() == Some("$ref") {
                        if let Some(r) = val.as_str().and_then(|r| r.strip_prefix("#/")) {
                            let mut cur = doc;
                            for seg in r.split('/') {
                                cur = &cur[seg];
                            }
                            if cur.is_null() {
                                bad.push(r.to_string());
                            }
                        }
                    }
                    walk(val, doc, bad);
                }
            }
            serde_yaml::Value::Sequence(s) => s.iter().for_each(|i| walk(i, doc, bad)),
            _ => {}
        }
    }
    let doc = load();
    let mut bad = Vec::new();
    walk(&doc, &doc, &mut bad);
    assert!(bad.is_empty(), "dangling $ref: {bad:?}");
}

#[test]
fn openapi_node_status_reports_the_build() {
    let doc = load();
    let schemas = &doc["components"]["schemas"];
    assert!(schemas["NodeStatus"]["properties"]["build"].is_mapping());
    for f in ["version", "commit", "commitDate", "channel"] {
        assert!(
            schemas["NodeBuild"]["properties"][f].is_mapping(),
            "NodeBuild.{f}"
        );
    }
}

#[test]
fn openapi_has_agent_draft_permissions() {
    let doc = load();
    let path = &doc["paths"]["/v1/agents/{urn}/permissions"];
    let schema_ref = "#/components/schemas/AgentPermissions";
    let get = &path["get"];
    assert!(get.is_mapping(), "missing GET permissions");
    for code in ["200", "400", "403", "404"] {
        assert!(get["responses"][code].is_mapping(), "GET missing {code}");
    }
    assert_eq!(
        get["responses"]["200"]["content"]["application/json"]["schema"]["$ref"].as_str(),
        Some(schema_ref)
    );
    let put = &path["put"];
    assert!(put.is_mapping(), "missing PUT permissions");
    for code in ["200", "400", "403", "404", "409"] {
        assert!(put["responses"][code].is_mapping(), "PUT missing {code}");
    }
    assert_eq!(
        put["requestBody"]["content"]["application/json"]["schema"]["$ref"].as_str(),
        Some(schema_ref)
    );
    let params = put["parameters"].as_sequence().unwrap();
    assert!(params
        .iter()
        .any(|p| p["$ref"].as_str() == Some("#/components/parameters/IdempotencyKeyHeader")));
    for p in ["effective", "explain"] {
        let route = format!("/v1/agents/{{urn}}/permissions/{p}");
        assert!(
            doc["paths"][route.as_str()]["get"].is_mapping(),
            "missing {route}"
        );
    }
    assert!(doc["components"]["schemas"]["AgentPermissions"].is_mapping());
}

#[test]
fn openapi_has_permissions_migrate() {
    let doc = load();
    let post = &doc["paths"]["/v1/agents/{urn}/permissions/migrate"]["post"];
    assert!(post.is_mapping(), "missing POST permissions/migrate");
    for code in ["200", "400", "403", "404", "409"] {
        assert!(post["responses"][code].is_mapping(), "missing {code}");
    }
    let params = post["parameters"].as_sequence().unwrap();
    assert!(params
        .iter()
        .any(|p| p["$ref"].as_str() == Some("#/components/parameters/IdempotencyKeyHeader")));
    assert!(params.iter().any(|p| p["name"].as_str() == Some("force")));
    let report = &doc["components"]["schemas"]["PermissionsMigrationReport"];
    for field in ["converted", "keptAdvanced", "unmapped", "behaviourChanges"] {
        assert!(report["properties"][field].is_mapping(), "missing {field}");
    }
}

#[test]
fn openapi_answers_fix_cards_through_change_requests() {
    let doc = load();
    assert!(
        doc["paths"]["/v1/fix-requests"].is_null(),
        "POST /v1/fix-requests was removed"
    );
    let post = &doc["paths"]["/v1/change-requests/{id}/decide"]["post"];
    assert!(
        post.is_mapping(),
        "missing POST /v1/change-requests/{{id}}/decide"
    );
    for code in ["200", "400", "403", "404", "409", "429"] {
        assert!(post["responses"][code].is_mapping(), "missing {code}");
    }
    assert_eq!(
        post["responses"]["404"]["content"]["application/json"]["example"]["message"].as_str(),
        Some("denial not found")
    );
    let params = post["parameters"].as_sequence().unwrap();
    assert!(params
        .iter()
        .any(|p| p["$ref"].as_str() == Some("#/components/parameters/IdempotencyKeyHeader")));
    let schema = &doc["components"]["schemas"]["DenialFixAnswer"];
    for field in ["request", "note", "existing", "next"] {
        assert!(schema["properties"][field].is_mapping(), "missing {field}");
    }
    assert_eq!(
        schema["properties"]["request"]["$ref"].as_str(),
        Some("#/components/schemas/ChangeRequest")
    );
    let request = &doc["components"]["schemas"]["ChangeRequest"];
    for field in ["id", "source", "state"] {
        assert!(
            request["properties"][field].is_mapping(),
            "missing request.{field}"
        );
    }
    assert!(doc["components"]["schemas"]["FixRequest"].is_null());
}

#[test]
fn openapi_refresh_drift_lists_every_value_the_route_answers() {
    let doc = load();
    let drift = &doc["components"]["schemas"]["RefreshMcpResponse"]["properties"]["drift"];
    let values: Vec<&str> = drift["enum"]
        .as_sequence()
        .expect("drift enum")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    // `adopted` is the tools-pending recovery of a connector sign-in.
    for v in ["identical", "shrunk", "reapproved", "upgraded", "adopted"] {
        assert!(values.contains(&v), "drift enum lacks {v}: {values:?}");
    }
}

#[test]
fn openapi_has_agent_access_routes() {
    let doc = load();
    let paths = &doc["paths"];
    // (path, methods): the Phase 1 writes and the Phase 2 routes of design/agent-access.md.
    for (path, methods) in [
        ("/v1/catalog/agents", &["get"][..]),
        ("/v1/agents/{urn}/access-policy", &["put"]),
        ("/v1/agents/{urn}/access", &["post", "delete"]),
        ("/v1/agents/{urn}/access/{userId}/revoke", &["post"]),
        ("/v1/agents/{urn}/admins", &["get", "put"]),
        ("/v1/me/access", &["get"]),
        ("/v1/access-requests", &["get"]),
        ("/v1/access-requests/{id}/decide", &["post"]),
    ] {
        assert!(paths[path].is_mapping(), "missing path {path}");
        for method in methods {
            assert!(paths[path][*method].is_mapping(), "missing {method} {path}");
        }
    }
    // Every access write takes the replay key and names the replay 409.
    for (path, method) in [
        ("/v1/agents/{urn}/access-policy", "put"),
        ("/v1/agents/{urn}/access", "post"),
        ("/v1/agents/{urn}/access", "delete"),
        ("/v1/agents/{urn}/access/{userId}/revoke", "post"),
        ("/v1/agents/{urn}/admins", "put"),
        ("/v1/access-requests/{id}/decide", "post"),
    ] {
        let op = &paths[path][method];
        let params = op["parameters"].as_sequence().expect("parameters");
        assert!(
            params.iter().any(|p| p["$ref"]
                .as_str()
                .is_some_and(|r| r.ends_with("ReplayKeyHeader"))),
            "{method} {path} lacks the replay key"
        );
        assert!(
            op["responses"]["409"].is_mapping(),
            "{method} {path} lacks the 409"
        );
    }
    // The routes behind `catalog:read` answer 403 for a key without it.
    for (path, method) in [
        ("/v1/catalog/agents", "get"),
        ("/v1/agents/{urn}/access", "post"),
        ("/v1/agents/{urn}/access", "delete"),
        ("/v1/agents/{urn}/admins", "get"),
        ("/v1/me/access", "get"),
        ("/v1/access-requests", "get"),
    ] {
        assert!(
            paths[path][method]["responses"]["403"].is_mapping(),
            "{method} {path} lacks the 403"
        );
    }
    let schemas = &doc["components"]["schemas"];
    for s in [
        "AgentAccessPolicy",
        "AccessRequest",
        "AccessState",
        "CatalogAgent",
        "ListCatalogAgentsResponse",
        "ListAccessRequestsResponse",
        "AgentAdmin",
        "ListAgentAdminsResponse",
        "PutAgentAdminsRequest",
        "PutAgentAccessPolicyRequest",
        "PutAgentAccessPolicyResponse",
        "RequestAgentAccessRequest",
        "RequestAgentAccessResponse",
        "DecideAccessRequestRequest",
        "DecideAccessRequestResponse",
        "RevokeAgentAccessRequest",
        "RevokeAgentAccessResponse",
    ] {
        assert!(schemas[s].is_mapping(), "missing schema {s}");
    }
    let me = &schemas["GetMeResponse"]["properties"];
    assert!(me["adminOfAgents"].is_mapping());
    assert!(me["pendingAccessRequests"].is_mapping());
    let responses = &doc["components"]["responses"];
    assert!(responses["AgentNotFound"].is_mapping());
    assert!(responses["ReplayConflict"].is_mapping());
}

#[test]
fn openapi_has_app_routes() {
    let doc = load();
    let paths = &doc["paths"];
    for (path, methods) in [
        ("/v1/apps", &["get", "post"][..]),
        ("/v1/apps/{id}", &["get"]),
        ("/v1/apps/{id}/deactivate", &["post"]),
        ("/v1/apps/{id}/keys", &["get", "post"]),
        ("/v1/apps/{id}/owner", &["put"]),
    ] {
        assert!(paths[path].is_mapping(), "missing path {path}");
        for method in methods {
            assert!(paths[path][*method].is_mapping(), "missing {method} {path}");
        }
    }
    for schema in [
        "App",
        "CreateAppKeyRequest",
        "ReassignAppRequest",
        "ReassignAppResponse",
    ] {
        assert!(
            doc["components"]["schemas"][schema].is_mapping(),
            "missing schema {schema}"
        );
    }
    let params = paths["/v1/apps"]["post"]["parameters"]
        .as_sequence()
        .expect("parameters");
    assert!(params
        .iter()
        .any(|p| p["name"].as_str() == Some("Idempotency-Key")));
}

#[test]
fn openapi_has_people_mentions_and_request_threads() {
    let doc = load();
    let paths = &doc["paths"];
    let schemas = &doc["components"]["schemas"];
    // GET /v1/people: q, 200, 400, 403, 429.
    let people = &paths["/v1/people"]["get"];
    assert!(people.is_mapping(), "missing GET /v1/people");
    assert_eq!(people["parameters"][0]["name"].as_str(), Some("q"));
    for code in ["200", "400", "403", "429"] {
        assert!(people["responses"][code].is_mapping(), "people {code}");
    }
    // POST /v1/runs: mentions, 400 mention_invalid, 403.
    let runs = &paths["/v1/runs"]["post"];
    assert!(runs["responses"]["400"]["description"]
        .as_str()
        .is_some_and(|d| d.contains("mention_invalid:")));
    assert!(runs["responses"]["403"].is_mapping());
    assert!(schemas["CreateRunRequest"]["properties"]["mentions"].is_mapping());
    assert!(schemas["Mention"]["properties"]["userId"].is_mapping());
    // Request threads: origin kind and fromUser, ThreadRequest.
    let kinds = schemas["ThreadOrigin"]["properties"]["kind"]["enum"]
        .as_sequence()
        .expect("kinds");
    assert!(kinds.iter().any(|k| k.as_str() == Some("request")));
    assert!(schemas["ThreadOrigin"]["properties"]["fromUser"].is_mapping());
    let request = &schemas["ThreadRequest"];
    for field in ["requestId", "from", "message", "state", "createdAt"] {
        assert!(
            request["properties"][field].is_mapping(),
            "ThreadRequest.{field}"
        );
    }
    assert!(
        request["properties"]["endedAt"].is_mapping(),
        "AC2 adds endedAt"
    );
    // The thread read carries `request`, the messages read carries `mentions`, the release 400.
    let thread = &paths["/v1/workspaces/{id}/threads/{thread}"]["get"]["responses"]["200"]
        ["content"]["application/json"]["schema"]["properties"];
    assert!(thread["request"].is_mapping());
    assert!(paths["/v1/agents/{urn}/release"]["post"]["responses"]["400"].is_mapping());
}

#[test]
fn openapi_has_person_authors_and_request_ends() {
    let doc = load();
    let schemas = &doc["components"]["schemas"];
    let kinds: Vec<&str> = schemas["MessageAuthor"]["properties"]["kind"]["enum"]
        .as_sequence()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"person"), "{kinds:?}");
    for key in ["userId", "username"] {
        assert!(schemas["MessageAuthor"]["properties"][key].is_mapping());
    }
    let req = &schemas["ThreadRequest"]["properties"];
    let states: Vec<&str> = req["state"]["enum"]
        .as_sequence()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(states, ["open", "replied", "declined", "expired", "closed"]);
    assert!(req["endedAt"].is_mapping());
    let messages = doc["paths"]["/v1/workspaces/{id}/threads/{thread}/messages"]["get"]
        ["description"]
        .as_str()
        .unwrap();
    assert!(messages.contains("kind: request, requestId, outcome"));
    let release = doc["paths"]["/v1/agents/{urn}/release"]["post"]["description"]
        .as_str()
        .unwrap();
    assert!(
        release.contains("builtin:request_reply") && release.contains("builtin:request_decline")
    );
}

/// AH-R301 to AH-R303 (`app-home/3-widget-sizes.md` in Squrell-App).
#[test]
fn openapi_has_pin_columns_and_rows() {
    let spec: serde_json::Value = serde_json::to_value(load()).unwrap();
    let limits = |properties: &serde_json::Value| {
        for (name, most) in [("cols", 4), ("rows", 3)] {
            assert_eq!(properties[name]["type"], "integer", "{name}");
            assert_eq!(properties[name]["minimum"], 1, "{name}");
            assert_eq!(properties[name]["maximum"], most, "{name}");
        }
        assert_eq!(
            properties["size"]["enum"],
            serde_json::json!(["s", "m", "l"])
        );
    };
    let schemas = &spec["components"]["schemas"];
    limits(&schemas["Pin"]["properties"]);
    for field in ["cols", "rows", "size"] {
        let required = schemas["Pin"]["required"].as_array().unwrap();
        assert!(required.iter().any(|r| r == field), "{field}");
    }
    limits(&schemas["PinCreate"]["properties"]);
    assert_eq!(
        schemas["PinCreate"]["required"],
        serde_json::json!(["kind"])
    );
    let patch = &spec["paths"]["/v1/pins/{id}"]["patch"]["requestBody"]["content"]
        ["application/json"]["schema"];
    limits(&patch["properties"]);
    assert!(patch["required"].is_null(), "either form of a size will do");
}

/// AH-R401 to AH-R409 (`app-home/4-named-dashboards.md` in Squrell-App).
#[test]
fn openapi_has_dashboards() {
    let spec: serde_json::Value = serde_json::to_value(load()).unwrap();
    let paths = &spec["paths"];
    for (path, method, answers) in [
        ("/v1/dashboards", "get", &["200", "401", "403"][..]),
        ("/v1/dashboards", "post", &["201", "400", "403", "409"]),
        ("/v1/dashboards/order", "put", &["204", "400", "403"]),
        (
            "/v1/dashboards/{id}",
            "patch",
            &["200", "400", "403", "404", "409"],
        ),
        ("/v1/dashboards/{id}", "delete", &["204", "403", "404"]),
    ] {
        for answer in answers {
            let known = &paths[path][method]["responses"][answer];
            assert!(known.is_object(), "{method} {path} {answer}");
        }
    }
    let schemas = &spec["components"]["schemas"];
    assert_eq!(
        schemas["Dashboard"]["required"],
        serde_json::json!(["dashboardId", "name", "position"])
    );
    let pin = &schemas["Pin"];
    for field in ["dashboardId", "sidebar", "sidebarPosition"] {
        assert!(pin["properties"][field].is_object(), "Pin.{field}");
        let required = pin["required"].as_array().unwrap();
        assert!(required.iter().any(|r| r == field), "{field}");
    }
    let body = |path: &str, method: &str| {
        paths[path][method]["requestBody"]["content"]["application/json"]["schema"]["properties"]
            .clone()
    };
    for field in ["dashboardId", "sidebar", "position", "sidebarPosition"] {
        let known = &schemas["PinCreate"]["properties"][field];
        assert!(known.is_object(), "PinCreate.{field}");
    }
    let patch = body("/v1/pins/{id}", "patch");
    assert!(patch["dashboardId"].is_object() && patch["sidebar"].is_object());
    let list = &body("/v1/pins/order", "put")["list"];
    assert_eq!(list["enum"], serde_json::json!(["sidebar"]));
}

/// ME-R522 (`spec/features/memory/13-memory-routes.md`).
#[test]
fn openapi_has_the_memory_routes() {
    let spec: serde_json::Value = serde_json::to_value(load()).unwrap();
    let paths = &spec["paths"];
    let writes = ["400", "401", "403", "429", "503"];
    for (path, method, more) in [
        ("/v1/me/memories", "get", &[][..]),
        ("/v1/me/memories", "delete", &[]),
        ("/v1/me/memories/{id}", "patch", &["404", "409"]),
        ("/v1/me/memories/{id}", "delete", &["404"]),
    ] {
        let route = &paths[path][method];
        for answer in ["200"].iter().chain(&writes).chain(more) {
            let known = &route["responses"][answer];
            assert!(known.is_object(), "{method} {path} {answer}");
        }
        let key = route["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["$ref"] == "#/components/parameters/IdempotencyKeyHeader");
        assert_eq!(key, method != "get", "{method} {path}");
    }
    let names = |method: &str| -> Vec<String> {
        paths["/v1/me/memories"][method]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["name"].as_str().map(str::to_string))
            .collect()
    };
    assert_eq!(
        names("get"),
        ["scope", "kind", "agentUrn", "q", "pageSize", "pageToken"]
    );
    assert_eq!(names("delete"), ["agentUrn", "scope"]);
    let schemas = &spec["components"]["schemas"];
    assert_eq!(
        schemas["Memory"]["required"],
        serde_json::json!([
            "id",
            "kind",
            "text",
            "scope",
            "agentUrn",
            "agentName",
            "pinned",
            "savedAt"
        ])
    );
    for field in ["category", "lastUsedAt"] {
        assert!(
            schemas["Memory"]["properties"][field].is_object(),
            "{field}"
        );
    }
    let list = &schemas["ListMyMemoriesResponse"];
    assert_eq!(
        list["required"],
        serde_json::json!(["available", "memories", "nextPageToken"])
    );
    let change = &schemas["ChangeMyMemoryRequest"];
    assert_eq!(change["additionalProperties"], false);
    assert_eq!(change["minProperties"], 1);
    for field in ["text", "pinned", "scope"] {
        assert!(change["properties"][field].is_object(), "{field}");
    }
    let deleted = &schemas["DeleteMyMemoriesResponse"]["properties"]["deleted"];
    assert_eq!(deleted["type"], "integer");
}
