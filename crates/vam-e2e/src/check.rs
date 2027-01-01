//! `vam-e2e check`: validates the catalog, runs nothing.

use crate::catalog::{Catalog, CheckError};
use crate::lint::plan_number;
use crate::mock;
use crate::scenario::{Needs, Scenario, Status, Step, TAGS};
use crate::world::PieceKind;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn placeholder_re() -> Regex {
    Regex::new(r"\{\{(urn|name):([a-z0-9-]+)\}\}").unwrap()
}

fn kebab() -> Regex {
    Regex::new(r"^[a-z][a-z0-9]*(-[a-z0-9]+)*$").unwrap()
}

fn lint(errors: &mut Vec<CheckError>, path: &str, what: &str, name: &str) {
    if let Some(tok) = plan_number(name) {
        errors.push(CheckError::new(
            path,
            "plan-number",
            format!("{what} `{name}` carries a plan number (`{tok}`)"),
        ));
    }
}

/// Checks the catalog under `root` and returns every error (empty = clean).
pub fn check(root: &Path) -> Vec<CheckError> {
    let cat = Catalog::load(root);
    let mut errors = cat.errors.clone();
    let kebab = kebab();

    // World pieces.
    let mut piece_names = BTreeSet::new();
    let mut fixed_urns = BTreeSet::new();
    for (path, w) in &cat.pieces {
        let p = path.display().to_string();
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        lint(&mut errors, &p, "file", stem);
        lint(&mut errors, &p, "piece", &w.piece);
        if w.piece != stem {
            errors.push(CheckError::new(
                &p,
                "id-file",
                format!("piece `{}` must equal the file stem `{stem}`", w.piece),
            ));
        }
        if !kebab.is_match(&w.piece) {
            errors.push(CheckError::new(
                &p,
                "name",
                format!("piece `{}` must be kebab-case", w.piece),
            ));
        }
        if !piece_names.insert(w.piece.clone()) {
            errors.push(CheckError::new(
                &p,
                "duplicate",
                format!("duplicate piece `{}`", w.piece),
            ));
        }
        if w.scopes.is_some() && w.kind != PieceKind::Org {
            errors.push(CheckError::new(
                &p,
                "piece-body",
                "`scopes` belongs only to an `org` piece".to_string(),
            ));
        }
        if w.scopes
            .as_ref()
            .is_some_and(|l| l.is_empty() || l.iter().any(|s| s.trim().is_empty()))
        {
            errors.push(CheckError::new(
                &p,
                "piece-body",
                "`scopes` needs at least one non-empty entry".to_string(),
            ));
        }
        if w.egress.is_some() && w.kind != PieceKind::Secret {
            errors.push(CheckError::new(
                &p,
                "piece-body",
                "`egress` belongs only to a `secret` piece".to_string(),
            ));
        }
        if w.auth.is_some() && w.kind != PieceKind::Secret {
            errors.push(CheckError::new(
                &p,
                "piece-body",
                "`auth` belongs only to a `secret` piece".to_string(),
            ));
        }
        if let Some(e) = &w.egress {
            if e.binding_id.trim().is_empty() || e.allowed_destinations.is_empty() {
                errors.push(CheckError::new(
                    &p,
                    "piece-body",
                    "`egress` needs a bindingId and at least one allowedDestinations entry"
                        .to_string(),
                ));
            }
        }
        if let Some(u) = &w.username {
            let shape = u.replace("{tag}", "");
            let bad = w.kind != PieceKind::Org
                || shape.is_empty()
                || shape.matches('@').count() > 1
                || !shape
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._+@-".contains(c));
            if bad {
                errors.push(CheckError::new(
                    &p,
                    "piece-body",
                    "`username` belongs to an `org` piece and holds only letters, digits, `. _ + - @` (at most one `@`) and `{tag}`".to_string(),
                ));
            }
        }
        // `copies` is checked before the kind, so no other kind can carry it unnoticed. A deferred
        // piece keeps one identity for the later step, so it takes no copies.
        if w.copies.is_some() && (w.kind != PieceKind::Agent || w.fixed_urn || w.deferred) {
            errors.push(CheckError::new(
                &p,
                "piece-body",
                "`copies` is for an agent piece without `fixedUrn` or `deferred`",
            ));
        }
        if w.copies.is_some_and(|n| !(1..=50).contains(&n)) {
            errors.push(CheckError::new(&p, "piece-body", "`copies` is 1 to 50"));
        }
        match w.kind {
            PieceKind::Org | PieceKind::Secret | PieceKind::Broker => {}
            PieceKind::ReleaseServer => {
                if w.fixture.is_none() || w.tamper.as_deref().is_some_and(|t| t != "sum") {
                    errors.push(CheckError::new(
                        &p,
                        "piece-body",
                        "a release-server piece needs `fixture` (the files of the archive) and `tamper` is `sum` or omitted",
                    ));
                }
            }
            PieceKind::GitMarketplace => {
                if w.fixture.is_none()
                    || !w.url.as_deref().is_some_and(|u| u.starts_with("https://"))
                {
                    errors.push(CheckError::new(
                        &p,
                        "piece-body",
                        "a git-marketplace piece needs `fixture` and an https `url`",
                    ));
                }
                if w.needs_key && w.preconfigured {
                    errors.push(CheckError::new(
                        &p,
                        "piece-body",
                        "the preconfigured marketplace can't have a key: `needsKey` is for added ones",
                    ));
                }
            }
            PieceKind::MockProvider => {
                if !matches!(
                    w.provider.as_deref(),
                    Some(
                        "microsoft-login"
                            | "microsoft-graph"
                            | "linear-server"
                            | "filebox"
                            | "ticketdesk"
                            | "declared"
                            | "object-storage"
                            | "key-service"
                            | "aws-service"
                            | "token-service"
                    )
                ) {
                    errors.push(CheckError::new(
                        &p,
                        "piece-body",
                        "a mock-provider piece needs `provider: microsoft-login`, `microsoft-graph`, `linear-server`, `filebox`, `ticketdesk`, `declared`, `object-storage`, `key-service`, `aws-service` or `token-service`",
                    ));
                }
                if w.provider.as_deref() == Some("declared") {
                    // The publisher's test file is what the mock serves: it must be there and valid.
                    if let Err(e) = crate::engine::connectors::declared_test_file(w) {
                        errors.push(CheckError::new(
                            &p,
                            "piece-body",
                            format!("a declared mock-provider piece needs `fixture`, a listing directory with a valid `tests/connector-test.json`: {e}"),
                        ));
                    }
                }
            }
            PieceKind::McpConnection => {
                let ok = w.body.as_ref().is_some_and(|b| {
                    b["connectionId"].as_str().is_some_and(|c| !c.is_empty())
                        && b["url"].as_str().is_some_and(|u| u.starts_with("https://"))
                        && b["authMode"].as_str() == Some("oauth")
                        && b["oauth"].is_object()
                });
                if !ok {
                    errors.push(CheckError::new(
                        &p,
                        "piece-body",
                        "an mcp-connection piece needs body.connectionId, an https body.url, body.authMode: oauth and body.oauth",
                    ));
                }
            }
            PieceKind::WorkspaceSeed => {
                if w.fixture.is_none() || w.workspace_id.is_none() || w.thread.is_none() {
                    errors.push(CheckError::new(
                        &p,
                        "piece-body",
                        "a workspace-seed piece needs `fixture`, `workspaceId` and `thread`",
                    ));
                }
            }
            PieceKind::App => {
                let agent_ok = w.agent.as_deref().is_some_and(|a| {
                    w.requires.iter().any(|r| r == a)
                        && cat.piece(a).is_some_and(|x| x.kind == PieceKind::Agent)
                });
                let owner_ok = w
                    .requires
                    .iter()
                    .any(|r| cat.piece(r).is_some_and(|x| x.kind == PieceKind::Org));
                if !agent_ok || !owner_ok {
                    errors.push(CheckError::new(
                        &p,
                        "piece-body",
                        "an app piece needs `agent` (an agent piece in `requires`) and an org piece in `requires` (its owner)",
                    ));
                }
            }
            PieceKind::Agent | PieceKind::Playbook | PieceKind::Skill => {
                match w.urn() {
                Some(u) if u.contains("{{name}}") => {}
                // A playbook may carry a fixed urn so a mock script can name it, and an agent may with `fixedUrn`; each must be
                // unique in the world (a re-run puts the same document again).
                Some(u) if w.kind == PieceKind::Playbook || (w.kind == PieceKind::Agent && w.fixed_urn) => {
                    if !fixed_urns.insert(u.to_string()) {
                        errors.push(CheckError::new(
                            &p,
                            "piece-body",
                            format!("fixed urn `{u}` is used by another piece"),
                        ));
                    }
                }
                Some(_) => errors.push(CheckError::new(
                    &p,
                    "piece-body",
                    "body.spec.resourceId.urn must contain `{{name}}` (a playbook, or an agent with `fixedUrn: true`, may use a unique fixed urn)",
                )),
                None => errors.push(CheckError::new(
                    &p,
                    "piece-body",
                    "agent and playbook pieces need body.spec.resourceId.urn",
                )),
                }
            }
        }
        // `{{urn:<piece>}}` and `{{name:<piece>}}` may name only a piece this one requires.
        let text = w.body.as_ref().map(|b| b.to_string()).unwrap_or_default();
        for cap in placeholder_re().captures_iter(&text) {
            if !w.requires.iter().any(|r| r == &cap[2]) {
                errors.push(CheckError::new(
                    &p,
                    "piece-requires",
                    format!(
                        "`{{{{{}:{}}}}}` names a piece that is not in `requires`",
                        &cap[1], &cap[2]
                    ),
                ));
            }
        }
        // `{{ns}}` is the namespace of the identity that writes the piece: only a `put-draft` (or an
        // inline `chat`) knows it, so a piece that `given` writes or publishes cannot carry it.
        if text.contains("{{ns}}") && !w.written_by_step() {
            errors.push(CheckError::new(
                &p,
                "piece-body",
                "`{{ns}}` belongs only to a piece a step writes (a `deferred` playbook, or a `deferred` agent without `release`)",
            ));
        }
        for r in &w.requires {
            if cat.piece(r).is_none() {
                errors.push(CheckError::new(
                    &p,
                    "piece-requires",
                    format!("requires unknown piece `{r}`"),
                ));
            }
        }
    }
    // Cycles in `requires`.
    for (path, w) in &cat.pieces {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&str> = w.requires.iter().map(String::as_str).collect();
        while let Some(n) = stack.pop() {
            if n == w.piece {
                errors.push(CheckError::new(
                    path.display().to_string(),
                    "piece-requires",
                    format!("`{}` requires itself", w.piece),
                ));
                break;
            }
            if seen.insert(n) {
                if let Some(x) = cat.piece(n) {
                    stack.extend(x.requires.iter().map(String::as_str));
                }
            }
        }
    }

    // Benchmark tasks pin their task-set version (benchmark decision 3).
    let sets = if cat.scenarios.iter().any(|(_, s)| s.model.is_some()) {
        let f = root.join(crate::bench::TASK_SETS_FILE);
        match crate::bench::TaskSets::load(&f) {
            Ok(t) => Some(t),
            Err(e) => {
                errors.push(CheckError::new(f.display().to_string(), "task-set", e));
                None
            }
        }
    } else {
        None
    };

    // Scenarios.
    let mut ids: BTreeMap<String, usize> = BTreeMap::new();
    for (path, s) in &cat.scenarios {
        let p = path.display().to_string();
        let stem = path.file_stem().and_then(|x| x.to_str()).unwrap_or("");
        *ids.entry(s.id.clone()).or_default() += 1;
        check_scenario(&mut errors, &cat, &kebab, &p, stem, s);
        check_model(&mut errors, &p, s, sets.as_ref());
        check_cli_roots(&mut errors, root, &p, s);
        check_body_files(&mut errors, root, &p, s);
    }
    for (id, n) in ids {
        if n > 1 {
            errors.push(CheckError::new(
                root.join("scenarios").display().to_string(),
                "duplicate",
                format!("scenario id `{id}` is used {n} times"),
            ));
        }
    }
    // The live check list (HH-R140).
    errors.extend(crate::live::check(root, &cat));
    errors
}

fn check_scenario(
    errors: &mut Vec<CheckError>,
    cat: &Catalog,
    kebab: &Regex,
    p: &str,
    stem: &str,
    s: &Scenario,
) {
    lint(errors, p, "file", stem);
    lint(errors, p, "id", &s.id);
    if s.id != stem {
        errors.push(CheckError::new(
            p,
            "id-file",
            format!("id `{}` must equal the file stem `{stem}`", s.id),
        ));
    }
    if !kebab.is_match(&s.id) {
        errors.push(CheckError::new(
            p,
            "name",
            format!("id `{}` must be kebab-case", s.id),
        ));
    }
    if s.tags.is_empty() {
        errors.push(CheckError::new(p, "tags", "at least one tag is required"));
    }
    for t in &s.tags {
        lint(errors, p, "tag", t);
        if !TAGS.contains(&t.as_str()) {
            errors.push(CheckError::new(
                p,
                "tags",
                format!("unknown tag `{t}` (areas: {})", TAGS.join(" ")),
            ));
        }
    }
    if s.when.is_empty() {
        errors.push(CheckError::new(
            p,
            "steps",
            "`when` needs at least one step",
        ));
    }

    // given: pieces exist, aliases unique.
    let mut aliases = BTreeSet::new();
    let mut org_aliases = BTreeSet::new();
    let mut app_aliases = BTreeSet::new();
    let mut secret_aliases = BTreeSet::new();
    let mut mock_aliases = BTreeSet::new();
    // Pieces that hold a client secret value and tokens of their own (filebox, ticketdesk).
    let mut filebox_aliases = BTreeSet::new();
    // Pieces whose secrets are kept under their alias, so `api-call.absent` can judge them: the
    // client-secret holders, a declared piece (its API key) and the Linear mock (its bearer).
    let mut holder_aliases = BTreeSet::new();
    // Pieces a member's API key comes from (`connector-connect.apiKey`): a declared piece or Linear.
    let mut key_aliases = BTreeSet::new();
    let mut seen_filebox = false;
    let mut seen_ticketdesk = false;
    let mut seen_declared = false;
    let mut mkt_aliases = BTreeSet::new();
    let mut kinds: std::collections::BTreeMap<String, PieceKind> = Default::default();
    for g in &s.given {
        let (piece, alias) = (g.piece(), g.alias());
        if let Some(w) = cat.piece(piece) {
            kinds.insert(alias.to_string(), w.kind);
        }
        if cat
            .piece(piece)
            .is_some_and(|w| w.kind == PieceKind::GitMarketplace)
        {
            mkt_aliases.insert(alias.to_string());
        }
        if cat.piece(piece).is_some_and(|w| {
            w.needs_key || matches!(w.kind, PieceKind::Secret | PieceKind::McpConnection)
        }) {
            secret_aliases.insert(alias.to_string());
        }
        if cat.piece(piece).is_some_and(|w| w.kind == PieceKind::Org) {
            org_aliases.insert(alias.to_string());
        }
        if cat.piece(piece).is_some_and(|w| w.kind == PieceKind::App) {
            app_aliases.insert(alias.to_string());
        }
        if cat
            .piece(piece)
            .is_some_and(|w| w.kind == PieceKind::MockProvider)
        {
            mock_aliases.insert(alias.to_string());
            // Its signatures or tokens.
            if cat.piece(piece).is_some_and(|w| {
                matches!(w.provider.as_deref(), Some("aws-service" | "token-service"))
            }) {
                secret_aliases.insert(alias.to_string());
            }
            if cat
                .piece(piece)
                .is_some_and(|w| w.provider.as_deref() == Some("filebox"))
            {
                if seen_filebox {
                    errors.push(CheckError::new(
                        p,
                        "given",
                        format!(
                            "`{alias}` is a second filebox mock-provider piece: one listener holds one provider state"
                        ),
                    ));
                }
                seen_filebox = true;
                filebox_aliases.insert(alias.to_string());
                holder_aliases.insert(alias.to_string());
            }
            if cat
                .piece(piece)
                .is_some_and(|w| w.provider.as_deref() == Some("ticketdesk"))
            {
                if seen_ticketdesk {
                    errors.push(CheckError::new(
                        p,
                        "given",
                        format!(
                            "`{alias}` is a second ticketdesk mock-provider piece: its listeners hold one provider state"
                        ),
                    ));
                }
                seen_ticketdesk = true;
                // Its alias names the client secret a test sends and every token it issues.
                filebox_aliases.insert(alias.to_string());
                holder_aliases.insert(alias.to_string());
                secret_aliases.insert(alias.to_string());
            }
            if cat
                .piece(piece)
                .is_some_and(|w| w.provider.as_deref() == Some("declared"))
            {
                if seen_declared {
                    errors.push(CheckError::new(
                        p,
                        "given",
                        format!(
                            "`{alias}` is a second declared mock-provider piece: its listeners hold one provider state"
                        ),
                    ));
                }
                seen_declared = true;
                // Its alias names the API key it accepts and every key it replaced it with.
                holder_aliases.insert(alias.to_string());
                key_aliases.insert(alias.to_string());
                secret_aliases.insert(alias.to_string());
            }
            // The Linear mock's bearer is what a member types as an API key for an MCP connector.
            if cat
                .piece(piece)
                .is_some_and(|w| w.provider.as_deref() == Some("linear-server"))
            {
                holder_aliases.insert(alias.to_string());
                key_aliases.insert(alias.to_string());
                secret_aliases.insert(alias.to_string());
            }
            // A connection to Microsoft 365 made with the login mock holds tokens the runner made.
            if cat
                .piece(piece)
                .is_some_and(|w| w.provider.as_deref() == Some("microsoft-login"))
            {
                secret_aliases.insert("microsoft-365".to_string());
            }
            // The first `copies-settings` step stores a password that the runner made.
            if cat
                .piece(piece)
                .is_some_and(|w| w.provider.as_deref() == Some("object-storage"))
            {
                secret_aliases.insert(crate::engine::copies::PASSWORD_ALIAS.to_string());
            }
            // The filebox provider holds a client secret and issues tokens: its alias names them all.
            if cat
                .piece(piece)
                .is_some_and(|w| w.provider.as_deref() == Some("filebox"))
            {
                secret_aliases.insert(alias.to_string());
            }
        }
        lint(errors, p, "alias", alias);
        if cat.piece(piece).is_none() {
            errors.push(CheckError::new(
                p,
                "given",
                format!("unknown world piece `{piece}`"),
            ));
        }
        if !aliases.insert(alias.to_string()) {
            errors.push(CheckError::new(
                p,
                "given",
                format!("duplicate alias `{alias}` (use `as:` for a piece used twice)"),
            ));
        }
    }

    // Steps: expect families, alias references, chat labels.
    let mut chat_labels = BTreeSet::new();
    // (piece, identity) pairs an earlier `put-draft` wrote, for `urnOf`.
    let mut put_drafts: BTreeSet<(String, String)> = BTreeSet::new();
    let mut seen_cli_step = false;
    let mut copies_keys = std::collections::BTreeSet::new();
    for (pos, step) in s.steps() {
        match step {
            Step::Chat(c) => {
                refer(
                    errors,
                    p,
                    &pos,
                    &aliases,
                    c.agent().filter(|a| !a.starts_with("urn:vam:agent:")),
                );
                refer_org(errors, p, &pos, &org_aliases, c.identity());
                for text in std::iter::once(c.text()).chain(c.mentions().iter().map(String::as_str))
                {
                    refer_placeholders(errors, p, &pos, &org_aliases, text);
                }
                if let Some(crate::scenario::ThreadSel::ById(by)) = c.thread_sel() {
                    if let crate::scenario::ThreadIdSel::Remembered(id) = &by.id {
                        if !id.contains("{{")
                            || by.space.as_deref().is_none_or(|s| !s.contains("{{"))
                        {
                            errors.push(CheckError::new(
                                p,
                                "chat",
                                format!("{pos}: `thread.id` is `latest` or a remembered `{{{{var}}}}` with a `space` that is one too"),
                            ));
                        }
                    }
                }
                for m in c.mentions() {
                    if !m.starts_with('{') && !m.starts_with("usr_") {
                        errors.push(CheckError::new(
                            p,
                            "chat",
                            format!("{pos}: `mentions` entries are `{{<alias>.userId}}` or a user id, not `{m}`"),
                        ));
                    }
                }
                for (field, alias, want) in [
                    ("inline", c.inline(), PieceKind::Agent),
                    ("inlinePlaybook", c.inline_playbook(), PieceKind::Playbook),
                ] {
                    let Some(a) = alias else { continue };
                    refer(errors, p, &pos, &aliases, Some(a));
                    if kinds.get(a).is_some_and(|k| *k != want) {
                        errors.push(CheckError::new(
                            p,
                            "chat",
                            format!("{pos}: `{field}: {a}` must name a {want:?} piece"),
                        ));
                    }
                    if !c.refused() {
                        errors.push(CheckError::new(
                            p,
                            "chat",
                            format!("{pos}: `{field}` needs `refused: true` (vamd accepts no inline agent or playbook)"),
                        ));
                    }
                }
                if c.inline().is_some() && c.agent().is_some() {
                    errors.push(CheckError::new(
                        p,
                        "chat",
                        format!("{pos}: `inline` and `agent` are exclusive"),
                    ));
                }
                match c.label() {
                    Some(l) => {
                        lint(errors, p, "label", &l);
                        chat_labels.insert(l);
                    }
                    None => errors.push(CheckError::new(
                        p,
                        "label",
                        format!("{pos}: chat text needs an `e2e-step:<label>`"),
                    )),
                }
            }
            Step::StartPlaybook(sp) => {
                refer(errors, p, &pos, &aliases, Some(&sp.playbook));
                refer(errors, p, &pos, &aliases, sp.agent.as_deref());
                refer_org(errors, p, &pos, &org_aliases, sp.as_.as_deref());
                if let Some(l) = &sp.label {
                    lint(errors, p, "label", l);
                    chat_labels.insert(l.clone());
                }
            }
            Step::Expect(e) => {
                if let Some(copies) = &e.copies {
                    if let Some(key) = &copies.key {
                        refer_copies_key(errors, p, &pos, &copies_keys, key);
                    }
                    // Without the key nothing is opened, so these would say nothing.
                    let opens = copies.app.is_some() || copies.has.is_some();
                    let of_an_app = copies.absent || copies.has.is_some() || copies.owner.is_some();
                    if opens && copies.key.is_none() || of_an_app && copies.app.is_none() {
                        errors.push(CheckError::new(
                            p,
                            "expect-copies",
                            format!(
                                "{pos}: `app` needs `key`; `has`, `owner` and `absent` need `app`"
                            ),
                        ));
                    }
                }
                for f in [
                    e.fields.as_ref(),
                    e.thread_info.as_ref().map(|t| &t.fields),
                    e.thread_records.as_ref().map(|t| &t.fields),
                    e.receipt.as_ref().map(|t| &t.fields),
                    e.notifications.as_ref().and_then(|n| n.fields.as_ref()),
                ]
                .into_iter()
                .flatten()
                {
                    for text in crate::engine::identity::fields_texts(f) {
                        refer_placeholders(errors, p, &pos, &org_aliases, &text);
                    }
                }
                for m in crate::engine::notifications::check_expect(e, &org_aliases) {
                    errors.push(CheckError::new(p, "expect", format!("{pos}: {m}")));
                }
                for m in crate::engine::outcomes::check_expect(e, &aliases) {
                    errors.push(CheckError::new(p, "expect", format!("{pos}: {m}")));
                }
                if let Some(l) = &e.ledger {
                    if !aliases.contains(&l.piece) {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: `ledger.piece: {}` is not in `given`", l.piece),
                        ));
                    }
                }
                if let Some(c) = &e.connectors {
                    refer_org(errors, p, &pos, &org_aliases, c.as_.as_deref());
                    check_connector_id(errors, p, &pos, &c.id);
                }
                if let Some(m) = &e.marketplaces {
                    refer_mkt(errors, p, &pos, &mkt_aliases, Some(&m.marketplace));
                    refer_org(errors, p, &pos, &org_aliases, m.as_.as_deref());
                }
                if let Some(m) = &e.listings {
                    refer_mkt(errors, p, &pos, &mkt_aliases, Some(&m.marketplace));
                    refer_org(errors, p, &pos, &org_aliases, m.as_.as_deref());
                }
                if let Some(m) = &e.catalog {
                    refer_org(errors, p, &pos, &org_aliases, m.as_.as_deref());
                }
                if let Some(m) = &e.mock_requests {
                    refer_mock(errors, p, &pos, &mock_aliases, Some(&m.piece));
                    if !m.path.starts_with(['/', '*']) && !m.path.ends_with('*') {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: `mock-requests.path` must start with `/`"),
                        ));
                    }
                }
                if e.status.is_some()
                    && (e.refused != Some(true) || !(100..600).contains(&e.status.unwrap_or(0)))
                {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `status` is an HTTP status read with `refused: true`"),
                    ));
                }
                if e.families() != 1 {
                    errors.push(CheckError::new(p, "expect", format!("{pos}: an expect needs exactly one of run, event, approval, gate, step, file, thread, thread-records, thread-info, refused, node, receipt, plain-http, vmm, secret-absent, flood, grant, fire, spaces, threads, runs, scheduled-runs, ledger, notifications, notification-summary, connectors, mock-requests, marketplaces, listings, catalog, agent-stats, release-diff (has {})", e.families())));
                }
                if e.fields.is_some()
                    && e.event.is_none()
                    && e.approval.is_none()
                    && e.gate.is_none()
                {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `fields` is read by event, approval and gate expects only"),
                    ));
                }
                if e.tool.is_some() && e.event.is_none() && e.approval.is_none() {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `tool` is read by event and approval expects only"),
                    ));
                }
                if e.state.is_some() && (e.step.is_none() || e.gate.is_some()) {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `state` belongs with `step` (a step state), not a gate"),
                    ));
                }
                if e.node
                    .as_ref()
                    .and_then(|n| n.within.as_deref())
                    .is_some_and(|d| crate::engine::parse_duration(d).is_none())
                {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `node.within` must look like `30s`"),
                    ));
                }
                if e.node.as_ref().is_some_and(|n| n.fields.is_empty()) {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `node` needs at least one field"),
                    ));
                }
                if e.receipt
                    .as_ref()
                    .is_some_and(|r| r.fields.is_empty() && r.lacks.is_none())
                {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `receipt` needs at least one field or `lacks`"),
                    ));
                }
                if e.plain_http.as_deref().is_some_and(|v| v != "refused") {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `plain-http` supports only `refused`"),
                    ));
                }
                if e.vmm.as_ref().is_some_and(|v| !v.is_jailed()) {
                    errors.push(CheckError::new(
                        p,
                        "expect",
                        format!("{pos}: `vmm` supports only `jailed`"),
                    ));
                }
                for (family, v) in [("approval", &e.approval), ("gate", &e.gate)] {
                    if v.as_deref().is_some_and(|v| v != "pending") {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: `{family}` supports only `pending`"),
                        ));
                    }
                }
                if let Some(x) = &e.secret_absent {
                    if !secret_aliases.contains(&x.secret) {
                        errors.push(CheckError::new(
                            p,
                            "step-alias",
                            format!(
                                "{pos}: `secret: {}` is not a secret piece in `given`",
                                x.secret
                            ),
                        ));
                    }
                }
                if let Some(x) = &e.flood {
                    if x.rate_limited.is_none()
                        && x.retry_after.is_none()
                        && x.recovers.is_none()
                        && x.answers.is_none()
                    {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!(
                                "{pos}: `flood` needs rateLimited, retryAfter, recovers or answers"
                            ),
                        ));
                    }
                    if x.retry_after.as_deref().is_some_and(|v| v != "present") {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: `retryAfter` supports only `present`"),
                        ));
                    }
                    if !s
                        .steps()
                        .take_while(|(q, _)| *q != pos)
                        .any(|(_, st)| matches!(st, Step::Flood(_)))
                    {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: `flood` expects an earlier `flood` step"),
                        ));
                    }
                }
                if let Some(t) = &e.thread {
                    if t.max_bytes == Some(0) {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: thread `maxBytes` must be at least 1"),
                        ));
                    }
                    if !["user", "assistant", "tool", "system"].contains(&t.role.as_str()) {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!(
                                "{pos}: thread role `{}` is not one of user, assistant, tool, system",
                                t.role
                            ),
                        ));
                    }
                    if t.contains.trim().is_empty() {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: thread needs a non-empty `contains`"),
                        ));
                    }
                }
                if let Some(t) = &e.thread_records {
                    if t.absent == Some(true) && (t.min.is_some() || t.max.is_some()) {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: thread-records `absent` takes no `min` or `max`"),
                        ));
                    }
                    if t.min == Some(0) {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: thread-records `min` must be at least 1"),
                        ));
                    }
                    if t.fields.is_empty() && t.absent != Some(true) {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: thread-records needs `fields`"),
                        ));
                    }
                    if let Some(r) = &t.role {
                        if !["user", "assistant", "tool", "system"].contains(&r.as_str()) {
                            errors.push(CheckError::new(
                                p,
                                "expect",
                                format!("{pos}: thread-records role `{r}` is not one of user, assistant, tool, system"),
                            ));
                        }
                    }
                    if let Some(v) = &t.view {
                        if !["all", "context"].contains(&v.as_str()) {
                            errors.push(CheckError::new(
                                p,
                                "expect",
                                format!("{pos}: thread-records view `{v}` is not all or context"),
                            ));
                        }
                    }
                }
                if let Some(t) = &e.thread_info {
                    if t.fields.is_empty() {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: thread-info needs `fields`"),
                        ));
                    }
                }
                if let Some(ev) = &e.event {
                    if !crate::events::is_known(ev) {
                        errors.push(CheckError::new(
                            p,
                            "event",
                            format!(
                                "{pos}: `{ev}` is not a vamd event (try: {})",
                                crate::events::suggestions(ev).join(", ")
                            ),
                        ));
                    }
                }
                if let Some(f) = &e.file {
                    refer(errors, p, &pos, &aliases, f.agent.as_deref());
                    if [
                        f.present.is_some(),
                        f.absent.is_some(),
                        f.equals.is_some(),
                        f.contains.is_some(),
                    ]
                    .iter()
                    .filter(|b| **b)
                    .count()
                        != 1
                    {
                        errors.push(CheckError::new(
                            p,
                            "expect",
                            format!("{pos}: file needs exactly one of present, absent, equals, contains"),
                        ));
                    }
                }
            }
            Step::VerifyReceipt(v) => {
                for m in crate::engine::outcomes::check_step(step, &aliases) {
                    errors.push(CheckError::new(p, "verify-receipt", format!("{pos}: {m}")));
                }
                if v.tamper && v.pack {
                    errors.push(CheckError::new(
                        p,
                        "verify-receipt",
                        format!("{pos}: `tamper` and `pack` are separate checks, not both"),
                    ));
                }
            }
            Step::StopSession(r) => refer(errors, p, &pos, &aliases, r.agent.as_deref()),
            Step::RestartVamd(r) => {
                refer(errors, p, &pos, &aliases, r.agent.as_deref());
                check_node_env(errors, p, &r.node_env);
            }
            Step::Approve(d) | Step::Deny(d) => {
                let o = d.opts();
                refer_org(errors, p, &pos, &org_aliases, o.as_.as_deref());
                if let Some(g) = &o.gate {
                    if g.trim().is_empty() || o.always || o.amend.is_some() {
                        errors.push(CheckError::new(
                            p,
                            "gate",
                            format!(
                                "{pos}: `gate` names a step id and takes no `always` or `amend`"
                            ),
                        ));
                    }
                }
            }
            Step::DecideGate(g) => refer_org(errors, p, &pos, &org_aliases, g.as_.as_deref()),
            Step::Submit(s) => {
                refer_org(errors, p, &pos, &org_aliases, s.as_.as_deref());
                if s.gate.trim().is_empty() || s.response.is_empty() {
                    errors.push(CheckError::new(
                        p,
                        "submit",
                        format!("{pos}: `submit` names a gate step id and a non-empty `response`"),
                    ));
                }
            }
            Step::Send(m) => {
                refer_org(errors, p, &pos, &org_aliases, m.as_.as_deref());
                for text in
                    std::iter::once(m.text.as_str()).chain(m.mentions.iter().map(String::as_str))
                {
                    refer_placeholders(errors, p, &pos, &org_aliases, text);
                }
                // A queued message is a run prompt: its label is one a mock rule may use.
                chat_labels.extend(crate::scenario::label_of(&m.text));
            }
            Step::Answer(a) => refer_org(errors, p, &pos, &org_aliases, a.as_.as_deref()),
            Step::DecideTogether(d) => refer_org(errors, p, &pos, &org_aliases, d.as_.as_deref()),
            Step::Stop(_)
            | Step::KillGuest(_)
            | Step::RemoveSnapshot(_)
            | Step::DamageAppData(_)
            | Step::EmptyMachine(_)
            | Step::UseMachine(_)
            | Step::CleanUpAfter(_)
            | Step::SuspendDirEmpty(_)
            | Step::WaitSuspended(_)
            | Step::WaitPool(_) => {}
            Step::SpaceOfApp(a) => {
                if !app_aliases.contains(&a.app) {
                    errors.push(CheckError::new(
                        p,
                        "space-of-app",
                        format!("{pos}: `{}` is not an `app` piece of this scenario", a.app),
                    ));
                }
            }
            Step::PlaceOfApp(a) => lint(errors, p, "place-of-app", &a.as_),
            Step::CopiesKey(k) => {
                lint(errors, p, "copies-key", &k.as_);
                copies_keys.insert(k.as_.clone());
            }
            Step::CopiesSettings(c) => {
                if let Some(key) = &c.key {
                    refer_copies_key(errors, p, &pos, &copies_keys, key);
                }
            }
            Step::Restore(r) => refer_copies_key(errors, p, &pos, &copies_keys, &r.key),
            Step::CopiesStorage(c) => {
                let named = [
                    c.answers.is_some(),
                    c.another_machine.is_some(),
                    c.another_machines_people,
                    c.taken_over,
                    c.damage.is_some(),
                ];
                if named.iter().filter(|n| **n).count() != 1 {
                    errors.push(CheckError::new(
                        p,
                        "copies-storage",
                        format!(
                            "{pos}: one of `answers`, `another-machine`, `another-machines-people: true`, `damage` and `taken-over: true`"
                        ),
                    ));
                }
            }
            Step::NodeFilesLack(n) => {
                if n.text.len() < 8 {
                    errors.push(CheckError::new(
                        p,
                        "node-files-lack",
                        format!("{pos}: `text` has at least 8 bytes, or other data may hold it"),
                    ));
                }
            }
            Step::BrokerFilesLack(n) => {
                if n.text.len() < 8 {
                    errors.push(CheckError::new(
                        p,
                        "broker-files-lack",
                        format!("{pos}: `text` has at least 8 bytes, or other data may hold it"),
                    ));
                }
                let within = n.within.as_deref().map(crate::engine::parse_duration);
                if within == Some(None) {
                    errors.push(CheckError::new(
                        p,
                        "broker-files-lack",
                        format!("{pos}: `within` is a time such as `120s`"),
                    ));
                }
            }
            Step::NotificationMark(m) => {
                for msg in crate::engine::notifications::check_mark(m, &org_aliases) {
                    errors.push(CheckError::new(
                        p,
                        "notification-mark",
                        format!("{pos}: {msg}"),
                    ));
                }
            }
            Step::FireTrigger(f) => {
                // The label of the message the grant carries: a mock rule may use it.
                if let Some(l) = &f.label {
                    lint(errors, p, "label", l);
                    chat_labels.insert(l.clone());
                }
                if f.times == 0 {
                    errors.push(CheckError::new(
                        p,
                        "fire-trigger",
                        format!("{pos}: `times` must be at least 1"),
                    ));
                }
            }
            Step::RevokeGrant(_) => {}
            Step::EditAgentDraft(_) | Step::ReleaseAgent(_) => {
                for m in crate::engine::outcomes::check_step(step, &aliases) {
                    errors.push(CheckError::new(p, "step", format!("{pos}: {m}")));
                }
            }
            Step::PublishSkill(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                if !x.release && x.refused {
                    errors.push(CheckError::new(
                        p,
                        "publish-skill",
                        format!("{pos}: `release: false` and `refused: true` do not combine (a refused publish releases nothing)"),
                    ));
                }
            }
            Step::Cli(x) => {
                seen_cli_step = true;
                if x.args.is_empty() {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `cli` needs at least one argument"),
                    ));
                }
                match (x.exit, x.exit_code) {
                    (None, None) => errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `cli` needs `exit` or `exitCode`"),
                    )),
                    (Some(crate::scenario::CliExit::Ok), Some(c)) if c != 0 => {
                        errors.push(CheckError::new(
                            p,
                            "cli",
                            format!("{pos}: `exit: ok` does not combine with `exitCode: {c}`"),
                        ))
                    }
                    (Some(crate::scenario::CliExit::Fail), Some(0)) => {
                        errors.push(CheckError::new(
                            p,
                            "cli",
                            format!("{pos}: `exit: fail` does not combine with `exitCode: 0`"),
                        ))
                    }
                    _ => {}
                }
                for text in x
                    .args
                    .iter()
                    .chain(&x.contains)
                    .chain(&x.absent)
                    .chain(&x.matches)
                {
                    let _ = crate::engine::identity::expand_urns(text, false, |piece, who| {
                        refer(errors, p, &pos, &aliases, Some(piece));
                        refer_org(errors, p, &pos, &org_aliases, Some(who));
                        Some(String::new())
                    });
                    refer_placeholders(errors, p, &pos, &org_aliases, text);
                    for piece in crate::engine::identity::bare_urn_pieces(text) {
                        refer(errors, p, &pos, &aliases, Some(piece));
                    }
                }
                if x.root.from.is_some() == x.root.same {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `root` needs exactly one of `from` and `same`"),
                    ));
                }
                if x.contains.iter().chain(&x.absent).any(|t| t.is_empty()) {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `contains` and `absent` entries are not empty"),
                    ));
                }
                for m in &x.matches {
                    // `{{name}}` placeholders are replaced at run time; lint the rest.
                    if m.is_empty() || (!m.contains("{{") && regex::Regex::new(m).is_err()) {
                        errors.push(CheckError::new(
                            p,
                            "cli",
                            format!("{pos}: `matches` entry `{m}` is not a valid regex"),
                        ));
                    }
                }
                for (f, c) in &x.files {
                    if c.contains.is_none()
                        && c.absent.is_none()
                        && c.exists.is_none()
                        && !c.unchanged
                    {
                        errors.push(CheckError::new(
                            p,
                            "cli",
                            format!(
                                "{pos}: `files.{f}` needs `contains`, `absent`, `exists` or `unchanged`"
                            ),
                        ));
                    }
                    if c.count.is_some() && c.contains.is_none() {
                        errors.push(CheckError::new(
                            p,
                            "cli",
                            format!("{pos}: `files.{f}.count` needs `contains`"),
                        ));
                    }
                }
                if x.home.as_deref().is_some_and(|h| h != "tree") {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `home` is `tree` or omitted"),
                    ));
                }
                if x.exec.is_some() && (x.copy_cli.is_some() || !x.copy_bins.is_empty()) {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `exec` runs a file already in the tree; it takes no `copyCli` or `copyBins`"),
                    ));
                }
                if !x.copy_bins.is_empty() && x.copy_cli.is_none() {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `copyBins` needs `copyCli` (the programs go beside it)"),
                    ));
                }
                for b in &x.copy_bins {
                    if !matches!(
                        b.as_str(),
                        "vam-web-broker"
                            | "vam-schedule-broker"
                            | "vam-notify-broker"
                            | "vam-memory-broker"
                    ) {
                        errors.push(CheckError::new(
                            p,
                            "cli",
                            format!("{pos}: `copyBins` entry `{b}` is a broker binary"),
                        ));
                    }
                }
                if let Some(r) = &x.requests {
                    let ok = cat
                        .piece(&r.piece)
                        .is_some_and(|w| w.kind == PieceKind::ReleaseServer)
                        && s.given.iter().any(|g| g.alias() == r.piece);
                    if !ok {
                        errors.push(CheckError::new(
                            p,
                            "cli",
                            format!(
                                "{pos}: `requests.piece` names a `release-server` piece in `given`"
                            ),
                        ));
                    }
                }
                if x.cwd.as_deref().is_some_and(|c| c != "root") {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `cwd` is `root` or omitted"),
                    ));
                }
                if x.timeout == Some(0) {
                    errors.push(CheckError::new(
                        p,
                        "cli",
                        format!("{pos}: `timeout` is at least 1"),
                    ));
                }
                if x.as_.is_some() {
                    refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                }
            }
            Step::ConnectorNode(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                check_connector_id(errors, p, &pos, &x.id);
                if let Some(s) = x.client.as_ref().and_then(|c| c.client_secret.as_ref()) {
                    refer_filebox(
                        errors,
                        p,
                        &pos,
                        &filebox_aliases,
                        &s.piece,
                        "clientSecret.piece",
                    );
                }
            }
            Step::ConnectorConnect(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                check_connector_id(errors, p, &pos, &x.id);
                refer_mock(errors, p, &pos, &mock_aliases, x.piece.as_deref());
                if x.stored_scopes.is_some() && (x.id != "microsoft-365" || x.refused) {
                    errors.push(CheckError::new(
                        p,
                        "connector-connect",
                        format!("{pos}: `storedScopes` is for an accepted `microsoft-365` sign-in"),
                    ));
                }
                if let Some(k) = &x.api_key {
                    if !key_aliases.contains(&k.piece) {
                        errors.push(CheckError::new(
                            p,
                            "refs",
                            format!("{pos}: `apiKey.piece` names `{}`, which is not a declared or linear-server mock-provider piece in `given`", k.piece),
                        ));
                    }
                    if x.piece.is_some()
                        || x.url.is_some()
                        || x.via.is_some()
                        || x.tenant.is_some()
                        || x.upn.is_some()
                        || x.expires_in.is_some()
                    {
                        errors.push(CheckError::new(
                            p,
                            "connector-connect",
                            format!("{pos}: `apiKey` stands alone (no `piece`, `url`, `via`, `tenant`, `upn` or `expiresIn`)"),
                        ));
                    }
                }
            }
            Step::ApiCall(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                if !matches!(x.method.to_ascii_uppercase().as_str(), "GET" | "DELETE") {
                    errors.push(CheckError::new(
                        p,
                        "api-call",
                        format!("{pos}: `api-call.method` is GET or DELETE"),
                    ));
                }
                if !x.path.starts_with('/') {
                    errors.push(CheckError::new(
                        p,
                        "api-call",
                        format!("{pos}: `api-call.path` must start with `/`"),
                    ));
                }
                if let Some(a) = x.absent.as_deref() {
                    if !holder_aliases.contains(a) && !secret_aliases.contains(a) {
                        errors.push(CheckError::new(
                            p,
                            "refs",
                            format!("{pos}: `api-call.absent` names `{a}`, which is not a secret piece, or a filebox, ticketdesk, declared or linear-server mock-provider piece in `given`"),
                        ));
                    }
                }
            }
            Step::ConnectorCheck(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                check_connector_id(errors, p, &pos, &x.id);
            }
            Step::MockProvider(x) => {
                refer_mock(errors, p, &pos, &mock_aliases, Some(&x.piece));
            }
            Step::GitTag(x) => {
                refer_mkt(errors, p, &pos, &mkt_aliases, Some(&x.piece));
                lint(errors, p, "tag", &x.tag);
                if let Some(r) = &x.root {
                    if !r.same {
                        errors.push(CheckError::new(
                            p,
                            "git-tag",
                            format!("{pos}: `root` is `{{ same: true }}`"),
                        ));
                    }
                    if x.overlay.is_some() {
                        errors.push(CheckError::new(
                            p,
                            "git-tag",
                            format!("{pos}: `root` and `overlay` are two sources: use one"),
                        ));
                    }
                    if !seen_cli_step {
                        errors.push(CheckError::new(
                            p,
                            "git-tag",
                            format!("{pos}: `root: {{ same: true }}` needs an earlier `cli` step"),
                        ));
                    }
                }
            }
            Step::MarketplaceAdd(x) => {
                refer_mkt(errors, p, &pos, &mkt_aliases, Some(&x.piece));
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
            }
            Step::GitKey(x) => {
                refer_mkt(errors, p, &pos, &mkt_aliases, Some(&x.piece));
                if !secret_aliases.contains(&x.piece) {
                    errors.push(CheckError::new(
                        p,
                        "marketplace",
                        format!("{pos}: `{}` has no `needsKey`", x.piece),
                    ));
                }
            }
            Step::MarketplacePut(x) => {
                refer_mkt(errors, p, &pos, &mkt_aliases, Some(&x.marketplace));
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
            }
            Step::MarketplaceRefresh(x)
            | Step::MarketplaceInstall(x)
            | Step::MarketplaceUpdate(x) => {
                refer_mkt(errors, p, &pos, &mkt_aliases, Some(&x.marketplace));
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                let needs_listing = !matches!(step, Step::MarketplaceRefresh(_));
                if needs_listing && x.listing.is_none() {
                    errors.push(CheckError::new(
                        p,
                        "marketplace",
                        format!("{pos}: install and update need a `listing`"),
                    ));
                }
            }
            Step::Login(x) => {
                refer_org(errors, p, &pos, &org_aliases, Some(&x.as_));
                for text in x
                    .fields
                    .iter()
                    .flat_map(crate::engine::identity::fields_texts)
                {
                    refer_placeholders(errors, p, &pos, &org_aliases, &text);
                }
            }
            Step::ChangePassword(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                if x.as_.is_none() && x.via != crate::engine::identity::ChangeVia::Key {
                    errors.push(CheckError::new(
                        p,
                        "change-password",
                        format!("{pos}: `change-password` without `as` needs `via: key` (the bootstrap key has no session)"),
                    ));
                }
                if !(100..600).contains(&x.status) {
                    errors.push(CheckError::new(
                        p,
                        "change-password",
                        format!("{pos}: `status` must be an HTTP status"),
                    ));
                }
            }
            Step::CreateUser(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                if x.username.trim().is_empty() || !(100..600).contains(&x.status) {
                    errors.push(CheckError::new(
                        p,
                        "create-user",
                        format!("{pos}: `create-user` needs a `username` and an HTTP status"),
                    ));
                }
                refer_placeholders(errors, p, &pos, &org_aliases, &x.username);
            }
            Step::IdentityRequest(x) => {
                if x.credential == crate::engine::identity::Credential::AppKey {
                    if !app_aliases.contains(&x.as_) {
                        errors.push(CheckError::new(
                            p,
                            "step-alias",
                            format!("{pos}: `as: {}` is not an app piece in `given`", x.as_),
                        ));
                    }
                } else {
                    refer_org(errors, p, &pos, &org_aliases, Some(&x.as_));
                }
                for text in [Some(&x.path), x.contains.as_ref(), x.lacks.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    let _ = crate::engine::identity::expand_urns(text, false, |piece, who| {
                        refer(errors, p, &pos, &aliases, Some(piece));
                        refer_org(errors, p, &pos, &org_aliases, Some(who));
                        Some(String::new())
                    });
                    refer_placeholders(errors, p, &pos, &org_aliases, text);
                    for piece in crate::engine::identity::bare_urn_pieces(text) {
                        refer(errors, p, &pos, &aliases, Some(piece));
                    }
                }
                let mut texts: Vec<String> = Vec::new();
                if let Some(f) = &x.fields {
                    texts.extend(crate::engine::identity::fields_texts(f));
                }
                let mut collect = |v: &serde_yaml::Value| {
                    fn walk(v: &serde_yaml::Value, out: &mut Vec<String>) {
                        match v {
                            serde_yaml::Value::String(s) => out.push(s.clone()),
                            serde_yaml::Value::Mapping(m) => m.values().for_each(|v| walk(v, out)),
                            serde_yaml::Value::Sequence(q) => q.iter().for_each(|v| walk(v, out)),
                            _ => {}
                        }
                    }
                    walk(v, &mut texts);
                };
                if let Some(b) = &x.body {
                    collect(b);
                }
                for text in &texts {
                    let _ = crate::engine::identity::expand_urns(text, false, |piece, who| {
                        refer(errors, p, &pos, &aliases, Some(piece));
                        refer_org(errors, p, &pos, &org_aliases, Some(who));
                        Some(String::new())
                    });
                    refer_placeholders(errors, p, &pos, &org_aliases, text);
                    for piece in crate::engine::identity::bare_urn_pieces(text) {
                        refer(errors, p, &pos, &aliases, Some(piece));
                    }
                }
                if let Some(r) = &x.remember {
                    let blank =
                        |v: &Option<String>| v.as_deref().is_some_and(|t| t.trim().is_empty());
                    if r.as_.trim().is_empty()
                        || blank(&r.field)
                        || blank(&r.header)
                        || r.field.is_some() == r.header.is_some()
                    {
                        errors.push(CheckError::new(
                            p,
                            "identity-request",
                            format!("{pos}: `remember` needs an `as` and exactly one of `field` or `header`"),
                        ));
                    }
                    if let Some(h) = &r.header {
                        if *h != h.to_ascii_lowercase() {
                            errors.push(CheckError::new(
                                p,
                                "identity-request",
                                format!("{pos}: `remember.header` is a lower-case header name"),
                            ));
                        }
                    }
                }
                for (name, value) in x.request_headers.iter().flatten() {
                    let lower = name.to_ascii_lowercase();
                    if name.is_empty()
                        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                        || [
                            "authorization",
                            "idempotency-key",
                            "content-type",
                            "content-length",
                            "host",
                        ]
                        .contains(&lower.as_str())
                        || value.is_empty()
                    {
                        errors.push(CheckError::new(
                            p,
                            "identity-request",
                            format!("{pos}: `requestHeaders` `{name}` needs a header name (letters, digits, `-`; not Authorization, Idempotency-Key or Content-Type) and a value"),
                        ));
                    }
                    refer_placeholders(errors, p, &pos, &org_aliases, value);
                }
                if x.idempotency_key == Some(crate::engine::identity::IdempotencyKey::Omit(true)) {
                    errors.push(CheckError::new(
                        p,
                        "identity-request",
                        format!("{pos}: `idempotencyKey: true` is not a value; omit the field or use `false`"),
                    ));
                }
                if let Some(crate::engine::identity::IdempotencyKey::Fixed(k)) = &x.idempotency_key
                {
                    if k.trim().is_empty()
                        || k.len() > 100
                        || !k
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                    {
                        errors.push(CheckError::new(
                            p,
                            "identity-request",
                            format!("{pos}: `idempotencyKey` is 1 to 100 letters, digits, `-`, `_` or `.`"),
                        ));
                    }
                }
                if x.idempotency_key.is_some() && x.method.eq_ignore_ascii_case("get") {
                    errors.push(CheckError::new(
                        p,
                        "identity-request",
                        format!("{pos}: `idempotencyKey` is for writes; a get sends no key"),
                    ));
                }
                if x.is_raw() {
                    if x.body.is_some() && x.body_file.is_some() {
                        errors.push(CheckError::new(
                            p,
                            "identity-request",
                            format!("{pos}: `body` and `bodyFile` are two bodies; use one"),
                        ));
                    }
                    if x.pad_to.is_some() && x.body_file.is_none() {
                        errors.push(CheckError::new(
                            p,
                            "identity-request",
                            format!("{pos}: `padTo` pads a `bodyFile`; it needs one"),
                        ));
                    }
                    if x.content_type.is_some() && x.body_file.is_none() {
                        errors.push(CheckError::new(
                            p,
                            "identity-request",
                            format!("{pos}: `contentType` is for a `bodyFile`; it needs one"),
                        ));
                    }
                    if let Some(d) = &x.body_sha256 {
                        let hex = d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit());
                        if !hex && !(d.starts_with("{{") && d.ends_with("}}")) {
                            errors.push(CheckError::new(
                                p,
                                "identity-request",
                                format!("{pos}: `bodySha256` is 64 hex digits or a `{{{{remembered}}}}` word"),
                            ));
                        }
                    }
                    if let Some(h) = &x.headers {
                        for (name, m) in h {
                            let ok = !name.is_empty()
                                && match m {
                                    serde_yaml::Value::String(_) => true,
                                    serde_yaml::Value::Mapping(map) => {
                                        map.len() == 1
                                            && (map.get("present").is_some_and(|v| v.is_bool())
                                                || map.get("matches").is_some_and(|v| {
                                                    v.as_str().is_some_and(|r| {
                                                        regex::Regex::new(r).is_ok()
                                                    })
                                                }))
                                    }
                                    _ => false,
                                };
                            if !ok {
                                errors.push(CheckError::new(
                                    p,
                                    "identity-request",
                                    format!("{pos}: header `{name}` is a string, `{{ present: bool }}` or `{{ matches: <regex> }}`"),
                                ));
                            }
                        }
                    }
                }
                if x.contains.as_deref() == Some("") || x.lacks.as_deref() == Some("") {
                    errors.push(CheckError::new(
                        p,
                        "identity-request",
                        format!("{pos}: `contains` and `lacks` are not empty"),
                    ));
                }
                if !x.path.starts_with('/')
                    || !["get", "post", "put", "patch", "delete"]
                        .contains(&x.method.to_lowercase().as_str())
                    || !(100..600).contains(&x.status)
                {
                    errors.push(CheckError::new(
                        p,
                        "identity-request",
                        format!("{pos}: `identity-request` needs a method, a path starting with `/` and an HTTP status"),
                    ));
                }
            }
            Step::PutDraft(x) => {
                refer(errors, p, &pos, &aliases, Some(&x.piece));
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                if let Some(other) = x.urn_of.as_deref() {
                    refer_org(errors, p, &pos, &org_aliases, Some(other));
                    if x.as_.as_deref() == Some(other) {
                        errors.push(CheckError::new(
                            p,
                            "put-draft",
                            format!("{pos}: `urnOf` names another identity than `as`"),
                        ));
                    }
                    if !put_drafts.contains(&(x.piece.clone(), other.to_string())) {
                        errors.push(CheckError::new(
                            p,
                            "put-draft",
                            format!("{pos}: `urnOf: {other}` needs an earlier `put-draft` of `{}` as `{other}`", x.piece),
                        ));
                    }
                }
                if let Some(who) = x.as_.as_deref() {
                    put_drafts.insert((x.piece.clone(), who.to_string()));
                }
                if !(100..600).contains(&x.status) {
                    errors.push(CheckError::new(
                        p,
                        "put-draft",
                        format!("{pos}: `status` must be an HTTP status"),
                    ));
                }
            }
            Step::SetRole(x) => refer_org(errors, p, &pos, &org_aliases, Some(&x.as_)),
            Step::Fix(x) => refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref()),
            Step::CatalogWrite(x) => {
                refer_org(errors, p, &pos, &org_aliases, x.as_.as_deref());
                if !matches!(x.kind.as_str(), "agent" | "playbook" | "skill") {
                    errors.push(CheckError::new(
                        p,
                        "marketplace",
                        format!("{pos}: `kind` is agent, playbook or skill"),
                    ));
                }
                if !matches!(x.action.as_str(), "put" | "release" | "delete") {
                    errors.push(CheckError::new(
                        p,
                        "marketplace",
                        format!("{pos}: `action` is put, release or delete"),
                    ));
                }
            }
            Step::NodeNotify(_)
            | Step::LinkContact(_)
            | Step::UnlinkContact(_)
            | Step::NotifyPrefs(_)
            | Step::ChannelClick(_) => {}
            Step::StopBroker(_) | Step::StartBroker(_) => {}
            Step::WaitScheduledRun(w) => {
                // The label of the message the schedule carries: a mock rule may use it.
                if let Some(l) = &w.label {
                    lint(errors, p, "label", l);
                    chat_labels.insert(l.clone());
                }
                if w.within
                    .as_deref()
                    .is_some_and(|d| crate::engine::parse_duration(d).is_none())
                {
                    errors.push(CheckError::new(
                        p,
                        "wait-scheduled-run",
                        format!("{pos}: `within` must look like `30s`"),
                    ));
                }
            }
            Step::StreamOpen(o) => {
                refer_org(errors, p, &pos, &org_aliases, o.as_.as_deref());
                lint(errors, p, "name", &o.name);
            }
            Step::StreamExpect(x) => {
                if let Some(e) = &x.event {
                    if !crate::events::is_known(e)
                        && !e.starts_with("stream.")
                        && e != "reply.delta"
                        && e != "notifications.changed"
                    {
                        errors.push(CheckError::new(
                            p,
                            "stream-expect",
                            format!("{pos}: unknown event `{e}`"),
                        ));
                    }
                }
                if x.within
                    .as_deref()
                    .is_some_and(|d| crate::engine::parse_duration(d).is_none())
                {
                    errors.push(CheckError::new(
                        p,
                        "stream-expect",
                        format!("{pos}: `within` must look like `30s`"),
                    ));
                }
            }
            Step::StreamClose(_) | Step::VoiceLiveEnd(_) => {}
            Step::VoiceLive(x) => {
                if x.credential == crate::engine::identity::Credential::AppKey {
                    if !app_aliases.contains(&x.as_) {
                        errors.push(CheckError::new(
                            p,
                            "step-alias",
                            format!("{pos}: `as: {}` is not an app piece in `given`", x.as_),
                        ));
                    }
                } else {
                    refer_org(errors, p, &pos, &org_aliases, Some(&x.as_));
                }
                let held = x.end == crate::engine::voice_live::End::Hold;
                if held != x.name.is_some() {
                    errors.push(CheckError::new(
                        p,
                        "voice-live",
                        format!("{pos}: `name` and `end: hold` go together"),
                    ));
                }
            }
            Step::StreamText(x) => {
                let mut bad = |why: &str| {
                    errors.push(CheckError::new(p, "stream-text", format!("{pos}: {why}")))
                };
                let text = x.equals.is_some() || x.starts_with.is_some();
                let kinds = [
                    x.equals.is_some(),
                    x.starts_with.is_some(),
                    x.absent.is_some(),
                ];
                if kinds.iter().filter(|k| **k).count() != 1 {
                    bad("give exactly one of `equals`, `startsWith` and `absent`");
                }
                if text && x.reply.is_none() {
                    bad("`equals` and `startsWith` need a `reply`");
                }
                if x.absent
                    .as_ref()
                    .is_some_and(|a| a.is_empty() || a.iter().any(String::is_empty))
                {
                    bad("`absent` is a list of non-empty texts");
                }
                if x.before.as_ref().is_some_and(|b| {
                    !crate::events::is_known(&b.event) && !b.event.starts_with("stream.")
                }) {
                    bad("unknown `before.event`");
                }
                if [&x.within, &x.spread]
                    .into_iter()
                    .flatten()
                    .any(|d| crate::engine::parse_duration(d).is_none())
                {
                    bad("`within` and `spread` must look like `30s`");
                }
            }
            Step::WaitRun(w) => {
                refer(errors, p, &pos, &aliases, Some(&w.agent));
                refer_org(errors, p, &pos, &org_aliases, w.as_.as_deref());
                if let Some(l) = &w.label {
                    lint(errors, p, "label", l);
                    chat_labels.insert(l.clone());
                }
                if w.within
                    .as_deref()
                    .is_some_and(|d| crate::engine::parse_duration(d).is_none())
                {
                    errors.push(CheckError::new(
                        p,
                        "wait-run",
                        format!("{pos}: `within` must look like `30s`"),
                    ));
                }
            }
            Step::CreateSpace(c) => {
                lint(errors, p, "label", &c.label);
                // A literal URN names an agent a marketplace installed, as for `chat`.
                refer(
                    errors,
                    p,
                    &pos,
                    &aliases,
                    c.agent
                        .as_deref()
                        .filter(|a| !a.starts_with("urn:vam:agent:")),
                );
                refer_org(errors, p, &pos, &org_aliases, c.as_.as_deref());
            }
            Step::RenameSpace(x) => lint(errors, p, "label", &x.label),
            Step::RenameThread(x) => lint(errors, p, "label", &x.label),
            Step::BearerRequest(b) => {
                // The request is a run start whose prompt carries the `bearer` label.
                chat_labels.insert("bearer".to_string());
                if !b.path.starts_with('/')
                    || !["get", "post"].contains(&b.method.to_lowercase().as_str())
                {
                    errors.push(CheckError::new(
                        p,
                        "bearer-request",
                        format!("{pos}: `bearer-request` needs a get or post and a path starting with `/`"),
                    ));
                }
            }
            Step::SetNode(n) => {
                if n.allowed_models.is_empty()
                    || n.allowed_models.iter().any(|m| m.trim().is_empty())
                {
                    errors.push(CheckError::new(
                        p,
                        "set-node",
                        format!("{pos}: `set-node` needs a non-empty `allowedModels` of model ids"),
                    ));
                }
            }
            Step::NodeScript(x) => {
                // The script sends model messages whose `e2e-step:` labels `sends` names.
                chat_labels.extend(x.sends.iter().cloned());
                if !app_aliases.contains(&x.as_) {
                    errors.push(CheckError::new(
                        p,
                        "step-alias",
                        format!("{pos}: `as: {}` is not an app piece in `given`", x.as_),
                    ));
                }
                refer_org(errors, p, &pos, &org_aliases, x.owner_as.as_deref());
                if x.script.is_empty() || x.script.starts_with('/') || x.script.contains("..") {
                    errors.push(CheckError::new(
                        p,
                        "node-script",
                        format!("{pos}: `script` is a path from the repo root, without `..`"),
                    ));
                }
                if x.exit.is_none() {
                    errors.push(CheckError::new(
                        p,
                        "node-script",
                        format!("{pos}: a `node-script` step needs `exit: ok` or `exit: fail`"),
                    ));
                }
            }
            Step::ThreadContext(_) => {}
            Step::Sleep(w) => {
                if w.secs == 0 || w.secs > 60 {
                    errors.push(CheckError::new(
                        p,
                        "sleep",
                        format!("{pos}: `sleep` needs secs from 1 to 60"),
                    ));
                }
            }
            Step::Together(t) => {
                refer_org(errors, p, &pos, &org_aliases, t.as_.as_deref());
                if !(2..=8).contains(&t.requests.len()) {
                    errors.push(CheckError::new(
                        p,
                        "together",
                        format!("{pos}: `together` needs 2 to 8 requests"),
                    ));
                }
                for r in &t.requests {
                    let method = r.method.as_deref().unwrap_or("post").to_ascii_lowercase();
                    if !["get", "post", "put", "delete", "patch"].contains(&method.as_str())
                        || (method == "get" && r.body.is_some())
                        || !r.path.starts_with('/')
                        || !(100..600).contains(&r.status)
                    {
                        errors.push(CheckError::new(
                            p,
                            "together",
                            format!("{pos}: a `together` request needs a method of get, post, put, delete or patch (`body` needs a write), a path starting with `/` and an HTTP status"),
                        ));
                    }
                    refer_placeholders(errors, p, &pos, &org_aliases, &r.path);
                }
            }
            Step::Flood(f) => {
                refer_org(errors, p, &pos, &org_aliases, f.as_.as_deref());
                let method_ok = f.method.as_deref().is_none_or(|m| {
                    ["get", "post", "put", "delete", "patch"]
                        .contains(&m.to_ascii_lowercase().as_str())
                });
                if !method_ok
                    || (f.body.is_some()
                        && f.method
                            .as_deref()
                            .is_none_or(|m| m.eq_ignore_ascii_case("get")))
                {
                    errors.push(CheckError::new(
                        p,
                        "flood",
                        format!("{pos}: `flood` method is get, post, put, delete or patch, and `body` needs a write method"),
                    ));
                }
                if f.count == 0 || !f.path.starts_with('/') {
                    errors.push(CheckError::new(
                        p,
                        "flood",
                        format!("{pos}: `flood` needs a count of at least 1 and a path starting with `/`"),
                    ));
                }
            }
        }
    }

    // status / expectFail.
    match (s.status, &s.expect_fail) {
        (Status::Pending, None) => errors.push(CheckError::new(
            p,
            "expect-fail",
            "a pending scenario needs `expectFail {step, class}`",
        )),
        (Status::Active | Status::Retired, Some(_)) => errors.push(CheckError::new(
            p,
            "expect-fail",
            "only a pending scenario has `expectFail`",
        )),
        _ => {}
    }
    if let Some(ef) = &s.expect_fail {
        match ef.position() {
            Some(("given", _)) if !s.given.is_empty() => {}
            Some(("when", i)) if i < s.when.len() => {}
            Some(("then", i)) if i < s.then.len() => {}
            _ => errors.push(CheckError::new(
                p,
                "expect-fail",
                format!(
                    "step `{}` is not a step of this scenario (use given, when.N or then.N)",
                    ef.step
                ),
            )),
        }
    }

    check_node_env(errors, p, &s.node_env);
    if s.needs == Needs::Ui && !s.node_env.is_empty() {
        errors.push(CheckError::new(
            p,
            "nodeEnv",
            "a `needs: ui` scenario has no node to start",
        ));
    }

    // mock.
    let sends_model = s.steps().any(|(_, st)| {
        matches!(
            st,
            Step::Chat(_) | Step::StartPlaybook(_) | Step::NodeScript(_)
        )
    });
    if s.needs == Needs::Process && s.mock.is_empty() && sends_model {
        errors.push(CheckError::new(
            p,
            "mock",
            "a `needs: process` scenario that sends a model message needs a `mock:` block",
        ));
    }
    if !s.mock.is_empty() {
        lint(errors, p, "mock id", &s.id);
        match mock::to_script(s) {
            Err(e) => errors.push(CheckError::new(p, "mock", e)),
            Ok(_) => {
                let rule_labels: BTreeSet<String> = mock::rule_labels(s).into_iter().collect();
                for l in &rule_labels {
                    lint(errors, p, "mock label", l);
                    if !chat_labels.contains(l) {
                        errors.push(CheckError::new(
                            p,
                            "mock-label",
                            format!("mock rule step `{l}` is never sent by a step"),
                        ));
                    }
                }
                for l in &chat_labels {
                    if !rule_labels.contains(l) {
                        errors.push(CheckError::new(
                            p,
                            "mock-label",
                            format!("step label `{l}` has no mock rule with `when.step: {l}`"),
                        ));
                    }
                }
            }
        }
    }
}

/// An `identity-request` `bodyFile` is a file under `world/fixtures`, with no `..`.
fn check_body_files(errors: &mut Vec<CheckError>, root: &Path, p: &str, s: &Scenario) {
    for (pos, st) in s.steps() {
        let Step::IdentityRequest(x) = st else {
            continue;
        };
        let Some(f) = &x.body_file else { continue };
        let ok = !f.is_empty()
            && !f.starts_with('/')
            && !f.split('/').any(|c| c == "..")
            && root.join("world").join("fixtures").join(f).is_file();
        if !ok {
            errors.push(CheckError::new(
                p,
                "identity-request",
                format!("{pos}: `bodyFile` `{f}` is not a file under world/fixtures"),
            ));
        }
    }
}

/// A `cli` step's fixture directory exists under `world/fixtures`, and `same` follows another
/// `cli` step.
fn check_cli_roots(errors: &mut Vec<CheckError>, root: &Path, p: &str, s: &Scenario) {
    let mut seen = false;
    for (pos, st) in s.steps() {
        let Step::Cli(x) = st else { continue };
        if let Some(from) = &x.root.from {
            let dir = root.join("world").join("fixtures").join(from);
            if !dir.is_dir() {
                errors.push(CheckError::new(
                    p,
                    "cli",
                    format!("{pos}: fixture directory `{from}` is not under world/fixtures"),
                ));
            }
        } else if x.root.same && !seen {
            errors.push(CheckError::new(
                p,
                "cli",
                format!("{pos}: `root: {{ same: true }}` needs an earlier `cli` step"),
            ));
        }
        seen = true;
    }
}

/// The `model` block of a benchmark task: a pinned version, a known endpoint, mode `on`, a mock
/// to run it against, and k of at least 1.
fn check_model(
    errors: &mut Vec<CheckError>,
    p: &str,
    s: &Scenario,
    sets: Option<&crate::bench::TaskSets>,
) {
    let Some(m) = &s.model else { return };
    lint(errors, p, "task", &m.task);
    if m.k == 0 {
        errors.push(CheckError::new(p, "model", "`k` must be at least 1"));
    }
    if let Some(e) = m.route_error() {
        errors.push(CheckError::new(p, "model", e));
    }
    if m.modes.is_empty() || m.modes.iter().any(|x| x != "on") {
        errors.push(CheckError::new(
            p,
            "model",
            "`modes` may only hold `on` (machine off comes with its own mode)",
        ));
    }
    if s.mock.is_empty() {
        errors.push(CheckError::new(
            p,
            "model",
            "a `model` scenario needs a `mock:` block for `--bench --mock`",
        ));
    }
    if let Some(e) = &m.endpoint {
        if vam_inference::ModelCatalog::new().get(e).is_none() {
            errors.push(CheckError::new(
                p,
                "model",
                format!("endpoint `{e}` is not in the model catalog"),
            ));
        }
    }
    if let Some(t) = &m.timeout {
        if crate::engine::parse_duration(t).is_none() {
            errors.push(CheckError::new(p, "model", format!("bad timeout `{t}`")));
        }
    }
    if let Some(sets) = sets {
        if let Err(e) = sets.check(&m.version, &m.task) {
            errors.push(CheckError::new(p, "task-set", e));
        }
    }
}

/// `as:` must name an `org` piece of `given`.
/// Every `{<alias>.<word>}` in `text` names an org alias in `given` and a known word.
fn refer_placeholders(
    errors: &mut Vec<CheckError>,
    p: &str,
    pos: &str,
    orgs: &BTreeSet<String>,
    text: &str,
) {
    for (alias, word) in crate::engine::identity::placeholders(text) {
        if !crate::engine::identity::PLACEHOLDER_FIELDS.contains(&word) {
            errors.push(CheckError::new(
                p,
                "step-placeholder",
                format!(
                    "{pos}: `{{{alias}.{word}}}` is not a placeholder (userId, username or USERNAME)"
                ),
            ));
        } else if !orgs.contains(alias) {
            errors.push(CheckError::new(
                p,
                "step-alias",
                format!("{pos}: `{{{alias}.{word}}}` names `{alias}`, which is not an org piece in `given`"),
            ));
        }
    }
}

fn refer_org(
    errors: &mut Vec<CheckError>,
    p: &str,
    pos: &str,
    orgs: &BTreeSet<String>,
    a: Option<&str>,
) {
    if let Some(a) = a {
        if !orgs.contains(a) {
            errors.push(CheckError::new(
                p,
                "step-alias",
                format!("{pos}: `as: {a}` is not an org piece in `given`"),
            ));
        }
    }
}

fn refer(
    errors: &mut Vec<CheckError>,
    p: &str,
    pos: &str,
    aliases: &BTreeSet<String>,
    a: Option<&str>,
) {
    if let Some(a) = a {
        if !aliases.contains(a) {
            errors.push(CheckError::new(
                p,
                "step-alias",
                format!("{pos}: `{a}` is not in `given`"),
            ));
        }
    }
}

fn check_connector_id(errors: &mut Vec<CheckError>, p: &str, pos: &str, id: &str) {
    if !kebab().is_match(id) {
        errors.push(CheckError::new(
            p,
            "connector",
            format!("{pos}: connector id `{id}` must be kebab-case"),
        ));
    }
}

/// `nodeEnv`: only the node's own settings, never a secret or a runner variable.
fn check_node_env(
    errors: &mut Vec<CheckError>,
    p: &str,
    env: &std::collections::BTreeMap<String, String>,
) {
    for k in env.keys() {
        let ok = (k.starts_with("VAMD_") || k.starts_with("VAM_"))
            && k.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !ok {
            errors.push(CheckError::new(
                p,
                "nodeEnv",
                format!("`{k}` is not a node setting: names start with VAMD_ or VAM_"),
            ));
        }
    }
}

/// A `git-marketplace` alias named by a step must be in `given`.
fn refer_mkt(
    errors: &mut Vec<CheckError>,
    p: &str,
    pos: &str,
    mkts: &BTreeSet<String>,
    alias: Option<&str>,
) {
    if let Some(a) = alias.filter(|a| !mkts.contains(*a)) {
        errors.push(CheckError::new(
            p,
            "refs",
            format!("{pos}: `{a}` is not a git-marketplace piece in `given`"),
        ));
    }
}

/// A `mock-provider` alias named by a step must be in `given`.
/// `alias` must be a filebox mock-provider piece in `given`: only its secret and tokens are kept
/// under the alias the runner searches for.
fn refer_filebox(
    errors: &mut Vec<CheckError>,
    p: &str,
    pos: &str,
    filebox: &BTreeSet<String>,
    alias: &str,
    what: &str,
) {
    if !filebox.contains(alias) {
        errors.push(CheckError::new(
            p,
            "refs",
            format!("{pos}: `{what}` names `{alias}`, which is not a filebox mock-provider piece in `given`"),
        ));
    }
}

fn refer_copies_key(
    errors: &mut Vec<CheckError>,
    p: &str,
    pos: &str,
    made: &BTreeSet<String>,
    name: &str,
) {
    if !made.contains(name) {
        errors.push(CheckError::new(
            p,
            "refs",
            format!("{pos}: no `copies-key` before this step is named `{name}`"),
        ));
    }
}

fn refer_mock(
    errors: &mut Vec<CheckError>,
    p: &str,
    pos: &str,
    mocks: &BTreeSet<String>,
    alias: Option<&str>,
) {
    if let Some(a) = alias.filter(|a| !mocks.contains(*a)) {
        errors.push(CheckError::new(
            p,
            "refs",
            format!("{pos}: `{a}` is not a mock-provider piece in `given`"),
        ));
    }
}
