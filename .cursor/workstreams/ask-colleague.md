# Workstream: Ask a colleague (Primary agent, Part 2)

```yaml
status: active
slug: ask-colleague
current_phase: AC0
branch: feat/ask-colleague           # VAM and Squrell-App
design_docs:
  - design/ask-colleague.md           # approved 2026-12-05
specs:
  - spec/features/ask-colleague/0-display-names.md   # AC0, approved 2026-12-05 (AC-R1 to AC-R18; Q2 answered 2026-12-07)
```

## Goal

A person tags a colleague in the app and asks through their own assistant; the colleague gets a
"Request from …" thread on her own assistant, and her approved reply comes back as a report into
the thread the ask came from. Everyone appears by display name, filled in by the server. Nobody
touches another person's agents or data. Done means AC0 to AC4 are released (VAM and Squrell-App
to `main`, the Squrell PA 1.2.0 listing in vam-marketplace) with their scenarios active and green.

## Out of scope

- Sender blocking, admin ask rules, nudges, deadlines, files in requests (design §10 decisions 3, 5, 7).
- A batch name lookup route (design §5).
- Renaming usernames over HTTP (`vamd --rename-user` stays offline only).
- A Decline button outside the assistant (design §10 decision 6).

## Locked decisions

Do not re-litigate without editing this list.

1. `users.display_name` is TEXT NULL: 1 to 64 characters (Unicode scalar values), trimmed, no
   control characters, never equal to another user's username ignoring ASCII letter case
   (deactivated, seeded and `marketplace:<id>` rows count; your own username is allowed), not
   unique; NULL shows the username (design §3; AC0 Q11). Format characters (O1, Roshan 2026-12-07): refuse Cc, bidi controls U+202A-202E, U+2066-2069, U+200E, U+200F, U+061C, and zero-width U+200B, U+2060, U+FEFF; allow U+200C and U+200D.
2. The person and an org admin may both set it, through two routes that need an `Idempotency-Key`
   (design §10 decisions 2 and 4; §5).
3. The server fills every person it returns; names are read from `users` when a response is built
   and never copied into another row; no batch lookup route (design §3, §5).
4. A person is `{userId, label, username}`; `label` is the display name, else the username (design §4).
5. Access requests and agent admins gain a flat `label` beside `userId` and `username`; `decidedBy`,
   `addedBy`, `updatedBy` stay ids (AC0 Q1).
6. Catalog records that carry `ownerUserId` (AgentRecord, GetAgentResponse, PlaybookRecord,
   SkillRecord, SkillPackageRecord) gain `owner` as a proto `Person`; `marketplace:<id>` owners get
   none; `PolicyRecord` gets nothing (AC0 Q2, Roshan 2026-12-07).
7. Thread `author` and `origin` do not change in AC0; `author.kind: you` keeps the label `You` (AC0 Q3; PA2 decision 3).
8. Existing notification titles do not change in AC0 (AC0 Q4).
9. A new username (create or offline rename) equal to another user's display name is 409
   `username_matches_display_name:` (AC0 Q5).
10. Both PUTs answer `{user}` (UserAccount) through two new response messages (AC0 Q6).
11. An admin may name a deactivated user; the `operator` row is 403 on the admin route;
    `marketplace:<id>` rows are 404; the operator names itself through `/v1/me` (AC0 Q7).
12. The login answer is a Rust struct, not a proto message: `displayName` goes on it and on the
    OpenAPI `LoginResponse` only (AC0 Q9).
13. CLI: `vam users create --display-name`, a NAME column in `vam users ls`, `vam users set-name`
    for admins; no member CLI (AC0 Q10; design §5).
14. One user shape everywhere: deactivate, both password routes and `/v1/login/refresh` gain
    `displayName` too (AC0 Q12).
15. An App key reaches only its allowlist; everything else is 403 before the handler
    (`api/auth.rs:156`, `:325-340`). People routes are refused for App keys (design §6).
16. Usernames are unique ignoring ASCII letter case (user-identity decision 16).
17. Proto changes are approved beyond the scope's "no proto change" (design §8, §10 decision 2;
    `Person` added by AC0 Q2).
18. Later phases: recipient picked with an @ picker and sent through the asker's assistant; 14-day
    expiry reported as `request.declined` reason `expired`; decline only through the assistant;
    text only; a tag counts only in the task that carried it (design §10 decisions 1, 3, 6, 7, 8).

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

Done phase sections are deleted; git history keeps them.

| Phase | Name | Done |
|---|---|---|

### Phase list (design §9)

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| AC0 | Display names in VAM: column, two PUT routes, `displayName` on create, login, `/v1/me`, users list; server-filled person on access requests, agent admins and catalog owners; CLI | S | nothing | breakdown below, awaiting approval |
| AC1 | Tag and send: `GET /v1/people`, `mentions`, `requests` table, `ask_person`, request thread, fenced request, `request.received`, `vam.request` card, asking-run receipt | M | AC0 | spec not written |
| AC2 | Answer and report back: `request_reply`, `request_decline`, generalised report queue, expiry and close sweep, the other two kinds, receipt chain | M | AC1 | spec not written |
| AC3a | App names (Squrell-App): header, Profile edit, org users, access requests, marketplace owners | S | AC0 JSON frozen | spec not written |
| AC3b | App requests (Squrell-App): @ picker and chips, request card and badge, "From" bubbles, notification kinds | M | AC1 and AC2 JSON frozen | spec not written |
| AC4 | Squrell PA 1.2.0 listing with the three tools on `ask` (vam-marketplace) | S | AC2 released; new vamd and runtime image on every node | spec not written |

### Phase AC0 — Display names

**Goal:** a user has a display name, set by themselves or an org admin; vamd returns it on the
user's identity, the login answer and the admin users list, and fills `label` / `owner` next to
the person fields it already returns, so the app never looks a name up.  
**Depends on:** nothing; lane `feat/ask-colleague` at a289829 (spec at 42ae776 = `main`).  
**Spec:** `spec/features/ask-colleague/0-display-names.md` (approved 2026-12-05; Q1, Q3–Q12
recommended; Q2 yes 2026-12-07).  
**Plan:** not approved (breakdown below).  
**Exit:** S1 to S6 `active` and green in CI; the unit tests named below green; every AC-R
`Status: met`; the must-stay-green set green.

#### Code map (verified on `origin/feat/ask-colleague` at a289829)

Every spec line ref holds (within two lines) unless noted.

- **Users store** (`crates/vam-orchestrator/src/users.rs`): add-column pattern
  `add_users_primary_agent_columns` `:1384-1399`, called from `initialize_users_schema` `:457-489`
  (a new `add_users_display_name_column` goes beside it). Name match `ensure_username_available`
  `:412-448` (`COLLATE NOCASE` at `:418-424`; it also refuses a username equal to another user's
  id); case-insensitive index `:498-532`. Scalar-value count `validate_username` `:1491-1495`.
  `UserRecord` `:138-153` (no `display_name` today), `parse_user_row` `:1357-1374`, and the three
  SELECT lists that feed it: `get_user_by_username` `:1118`, `list_users` `:1145` (hides
  `marketplace:%`, `:1139-1153`), `get_user_on` `:1530`. `UserRecord` has one constructor.
  Create: `create_managed_user_generated` `:816-830` → `create_generated_user_with` `:845-871` →
  `insert_user_row` `:873-924` (username check and INSERT under one connection lock). Rename:
  `update_username` `:1160-1196` (doc `:1154-1159`), same lock. Admin target guard
  `reject_operator_user_admin_target` `:334-341`; `admin_reset_user_password` `:1291-1300`
  (operator guard, then `get_user` by id only).
- **Marketplace owner rows**: `ensure_marketplace_owner` (`marketplace/installs.rs:402-414`)
  inserts `user_id = username = marketplace:<id>`, deactivated. `attach_{agent,playbook,skill,
  skill_package}_origins` `:232-307` are the post-pass pattern for filling records.
- **Routes**: registered in `api/mod.rs:134-160` (`/v1/me/primary-agent` at `:139`,
  `/v1/users/{id}/password` at `:148`). `user_account` `api/users_admin.rs:31-43` (the only
  `UserAccount` builder, used by create `:84`, deactivate `:123`, reset `:152`, `api/me.rs:177`).
  `create_user` `:53-89`; `list_users` scope check at `:95` (design §5 says `:92`, design drift
  only). `get_me` `api/me.rs:33-81` (`GetMeResponse` built `:59-75`; no user row → username is the
  id). `put_my_primary_agent` `api/me.rs:186-249` is the pattern for the member PUT (key → body →
  user row 403 → store). Error mapping (`api/error.rs`): `InvalidContract` 400 `:71`, `NotFound`
  404 `:78`, `Conflict` 409 `:85`, `PermissionDenied` 403 `:108`. PDP action names are free text.
- **Request bodies deny unknown fields**: `parse_json_body` → `vam_spec::encoding::json_to_proto`
  (`crates/vam-spec/src/encoding.rs:42-66`, prost-reflect default). Today `displayName` on
  `POST /v1/users` is 400 "unknown field"; that is S3's red reason.
- **Login**: `LoginResponse` `api/login.rs:27-36`, `From<IssuedSession>` `:43-54`, one writer
  `json_login_response` `:99-103` for login and refresh. `IssuedSession`
  (`session_tokens.rs:35-44`) is built only in `issue_session` (`:127-168`), from a `UserRecord`,
  for both `login_with_password` and `refresh_session` (`:185-192`). Adding `display_name` there
  covers both routes.
- **App key narrowing**: allowlist `api/auth.rs:156`, layer `:325-338`; unit-test module
  `:399-`, stub router pattern `:716-745`. Integration sweep
  `tests/apps_api.rs::the_route_sweep_finds_the_routes_and_an_app_key_reaches_none_but_its_own`
  (`:824`) already sends an App key to every `.route(` literal, so the two new routes are swept.
- **Access requests and admins**: `request_json` `api/agent_access.rs:796-823`, `admins_json`
  `:535-553`; the five request routes reach `request_json` at `:314`, `:457`, `:500`, `:704`, `:936`.
  The username comes from `access_view_on` (`agent_access.rs:803-817`, `get_user_on`) and from the
  `list_admins_on` join (`agent_access.rs:1074-1090`, `SELECT ad.user_id, u.username, …`).
- **Catalog records**: builders `agent_record_from_listing` (`catalog.rs:423-436`), playbooks
  `catalog.rs:1278`, skills `catalog.rs:1451`, `row_to_skill_package_record`
  (`skill_packages.rs:833-870`); owner id is `COALESCE(NULLIF(owner_user_id, ''), 'local')`, so an
  empty owner reads as the seeded `local` user. `GetAgentResponse` is copied from the record at
  `api/mod.rs:740-748`. The reads that attach origins are exactly the AC-R13 reads:
  `api/mod.rs:739` (GET agent), `:889` (list agents), `:986` (list skills), `:1019` (list
  playbooks), `api/skill_packages.rs:108` (list packages), `:165` (get package). Publish (`:87`) and
  release (`:224`) also answer a `SkillPackageRecord`, with no origin (open question O3). The
  package routes are `/v1/skills/packages…`, not the spec's `/v1/skill-packages` (O4).
- **Proto** (`proto/vam/v1/orchestrator.proto`): `UserAccount` `:674-684` (last field 8),
  `CreateUserRequest` `:687-697` (last 4), `GetMeResponse` `:746-769` (last 10),
  `GetAgentResponse` `:267-280` (last 7), `PlaybookRecord` `:352-366` (last 8), `SkillRecord`
  `:466-482` (last 9), `AgentRecord` `:492-508` (last 8), `SkillPackageRecord` `:510-…` (last 14),
  `PolicyRecord` `:293-305` (no owner). No `Person` message exists. Empty strings and unset
  messages are left out of the JSON (as `marketplaceDomain`). Struct literals to touch when fields
  are added: `SkillPackageRecord` about 18 literals without `..Default::default()` in 11 files
  (incl. `crates/vam-spec/src/validation.rs`, `tests/agent_check_tests.rs`,
  `tests/member_draft_agents_tests.rs`), `GetAgentResponse` 2 (`api/mod.rs:740`,
  `crates/vam-cli/tests/cli_tests.rs:296`), `UserAccount` 1, `GetMeResponse` 1; `CreateUserRequest`
  in the CLI uses `..Default::default()`. Baseline: `cargo run -p vam-spec --example
  generate_baseline` (`crates/vam-spec/examples/generate_baseline.rs:44-47`); compatibility test
  `crates/vam-spec/tests/conformance.rs:25`.
- **CLI** (`crates/vam-cli/src/cmd/users.rs`): `UsersCmd` `:8-24` (`create` needs `--username`,
  `--role`, `--password-from-env`), `format_users` `:68-95` (`USER ID USERNAME ROLE STATE`), test
  `:101-108`. `Client::put_json` (`client.rs:146`) mints an `Idempotency-Key` when given none. A
  400 prints the server message as "Wrong: …" (`http_error.rs:23-40`).
- **OpenAPI** (`docs/api/openapi.yaml`): `/v1/login` `:32`, `/v1/login/refresh` `:60`, `/v1/me`
  `:96`, `/v1/me/primary-agent` `:124` (pattern for a PUT), `/v1/users` `:492`, `/v1/users/{id}/password`
  `:591`; schemas `LoginResponse` `:5803`, `GetMeResponse` `:5829`, `UserAccount` `:6197`,
  `CreateUserRequest` `:6230`, `GetAgentResponse` `:6473`, `AgentRecord` `:6767`, `SkillRecord`
  `:6803`, `SkillPackageRecord` `:7310`, `AccessRequest` `:9193`, `AgentAdmin` `:9305`. **No
  `PlaybookRecord` schema and no `GET /v1/playbooks` entry** (only `put`, `:2609`). Shape tests live
  in `crates/vam-spec/tests/openapi_yaml.rs`. SDK: `sdk/typescript` `npm run gen`, checked by
  `check:gen` (`rust.yml:258`).
- **Docs**: `e2e/docs-features.yaml` rows `login-refresh-logout-who-am-i` (`:144`) and
  `users-and-roles-deactivate-password-reset-publish` (`:152`); page
  `docs/src/content/docs/getting-started/users-and-roles.md` (`proves` in frontmatter; a page may
  not cite a pending scenario, `vam-e2e` rule in `crates/vam-e2e/src/docs.rs:156`).
- **e2e runner** (`crates/vam-e2e/src/identity.rs`, README "Password steps"): `login` takes only
  `as, password, case, refused` (no `fields`), so a login answer cannot be read today.
  `identity-request` expands `{alias.userId|username|USERNAME}` and `{{remembered}}` in `path`,
  `body`, `contains`, `lacks` and `fields` values, **not in `fields` keys** (`:780-786`);
  `get_path` (`engine.rs:2962-2978`) picks an array element by index or by top-level `key=value`.
  A default org-piece username is `<piece>-<scenario>-<runTag>`, longer than 64 characters for
  these scenario ids, so a display name built from it fails for length; pieces with short custom
  usernames exist: `org-member-email` (`Ada.Lovelace+e2e-{tag}@Example.Test`) and
  `org-member-name-not-a-slug-other` (`.Bob-{tag}.@Example.Test`). `marketplace-access` with
  listing `open-notes` (org, open) installs `urn:vam:agent:access.community.example/community/open-helper`
  (as in `a-marketplace-listing-sets-the-access-of-the-agents-it-installs`). A pending scenario that
  fails at any step other than `expectFail.step` is "red (wrong reason)" and fails the run
  (`runner.rs:65-78`).
- **CI**: `scripts/ci/affected-crates.sh` forces workspace tests for `proto/` and any `vam-spec`
  file (`:16-26`, `:67-77`); `e2e/*` selects vam-e2e, vam-spec, vam-orchestrator, vam-cli,
  vam-schedule (`:85`); `docs/api/*` selects vam-spec and vam-orchestrator (`:87`); top-level
  `spec/*` selects vam-spec (`:84`). No VM path changes in AC0: every wave is `lane: no`.

#### Scenario delta (design/scenarios.md §9)

All six new, layer `process`, `needs: process`, ids verbatim from the spec. No world piece is
added (W0 reuses the pieces named in the code map).

| # | Scenario | Change | Proves | Given | Why / authoring notes for W0 |
|---|---|---|---|---|---|
| S1 | `a-member-sets-their-display-name-and-sees-it-everywhere-they-appear` | new | AC-R4, R5 (missing key), R10, R11, R14 | `org-member` as `member` | when.0 `PUT /v1/me/display-name {displayName: "  Ada Member e2e  "}` → 200, `user.displayName: "Ada Member e2e"`; `GET /v1/me` `displayName`; `login` with `fields: {displayName}` (runner, O5); put `""` → 200, `user.displayName` absent; `/v1/me` and a fresh login leave it out; put without key (`idempotencyKey: false`) → 400; `/v1/me` unchanged |
| S2 | `a-display-name-that-breaks-the-rules-is-refused` | new | AC-R2, R3 | `org-member-email` as `ada`, `org-member-name-not-a-slug-other` as `bob` | when.0 ada puts `"Ada Shared e2e"` → 200 (first step needs the route, so a missing route never passes a refusal early); bob puts a 65-character literal, `"Bob\tTab"`, and `"{ada.USERNAME}"` → each 400 `contains: "display_name_invalid:"`; bob's `/v1/me` has no `displayName`; bob puts `"{bob.username}"` → 200; bob puts `"Ada Shared e2e"` → 200. Default pieces would make `{ada.USERNAME}` longer than 64 and refused for length: a wrong reason that passes |
| S3 | `an-org-admin-names-a-user-and-creates-one-with-a-name` | new | AC-R6, R7, R8, R9 (create), R10 | `org-administrator` as `oadm`, `org-member` as `member`, `marketplace-access`, `org-admin` as `admin` (marketplace add/install) | when.0 `oadm` `POST /v1/users` body `{username: "{member.username}.named", password: <long literal>, role: member, displayName: "Ada Created e2e"}` → 200, `user.displayName`, `remember user.userId`; oadm names member `"named.member.e2e"` → 200; `GET /v1/users` `users.userId={{created}}.displayName` and `users.userId={member.userId}.displayName` (runner, O6); member calls the admin route → 403; unknown id → 404; `marketplace:` row (install `open-notes`, read `ownerUserId` of `open-helper`, remember) → 404; `operator` → 403; no key → 400; create with `"Bad\tName"` → 400 and `GET /v1/users` `lacks` its username; create with username `"Named.Member.E2E"` → 409 `contains: "username_matches_display_name:"` (fixed literals are safe on a reused node: that create is always refused) |
| S4 | `an-access-request-shows-the-requesters-display-name` | new | AC-R12, R14 | `org-admin`, `org-publisher` as `pub`, `org-member` as `member`, `agent-inline-probe` | copy the first three steps of `an-access-request-notifies-…` (put-draft, release, policy `(org, approval)`); member puts `"Member Asks e2e"` → 200; member requests access (202); pub `GET /v1/access-requests` `requests.0.userId`, `.username`, `.label: "Member Asks e2e"` (pub administers only this agent, so index 0 is safe); member clears; same read `requests.0.label: "{member.username}"` |
| S5 | `an-org-admin-names-users-from-the-cli` | new | AC-R15, R16 | `org-admin` as `admin`, `org-member` as `member` | `cli as: admin` `users create --username "{member.username}.cli" --role member --password-from-env E2E_PW --display-name "Ada L"` with `env: {E2E_PW: <literal>}` → ok, `contains: "Ada L"`; `users set-name "{member.userId}" "Ada Lovelace"` → ok; `users ls` → `contains: ["NAME", "Ada Lovelace", "Ada L"]`; `users set-name "{member.userId}" ""` → ok, `absent: ["Ada Lovelace"]` on that command's printed user (not on `ls`: a reused node may hold another run's "Ada Lovelace"). `root: { from: version/empty }` as the admins CLI scenario |
| S6 | `a-catalog-agent-shows-its-owners-display-name` | new | AC-R13 | `org-admin` as `admin`, `org-publisher` as `pub`, `org-member` as `member`, `agent-inline-probe`, `marketplace-access` | when.0 pub puts `"Pub Lisher e2e"` → 200; put-draft, release (no policy row = everyone, so the member lists it); member `GET /v1/agents` `records.ownerUserId={pub.userId}.owner.userId|label|username` (runner, O6); member `GET /v1/agents/{{urn:agent-inline-probe:pub}}` `owner.label`, `owner.username: "{pub.username}"`; admin adds, refreshes, installs `open-notes`; member reads `open-helper`: `ownerUserId` matches `^marketplace:`, `owner` absent |

Unit-test proven, no scenario (spec Proves lines): AC-R1 (migration), AC-R5 no-user-row and App
key cases, AC-R9 offline rename, AC-R18 (compatibility test). The refresh half of AC-R11, the
deactivated target of AC-R6, the deactivated, seeded and `marketplace:` rows of AC-R3, and the
format characters of AC-R2 are unit tests too (named in the items). AC-R17 is docs, read in review.

**Must stay green** (all exist and are `active`, from the spec):
`new-user-gets-a-generated-id-it-cannot-choose`, `email-username-signs-in-in-any-letter-case`,
`a-member-sets-their-assistant-and-sees-it-on-their-identity`,
`an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member`,
`an-agent-admin-names-other-admins-from-the-cli`. Call this set **R-ac**.

**Benchmark delta:** none. AC0 changes identity fields, not model behaviour; no line in
`design/benchmark.md` §1 moves and no baseline run is spent.

#### Items

- [ ] **AC-0.0** (W0, scenarios and runner; sets up the proof of AC-R2 to R16; no requirement
  flips): S1 to S6 as `status: pending` with `expectFail: { step: when.N, class: product }`, tags
  from the existing list (`members`, `permissions`), `guards` on the files the items below change.
  Runner (`crates/vam-e2e/src/identity.rs`, `check.rs`, `e2e/README.md` "Password steps"):
  (a) `login` takes `fields`, matched over the login answer with the shared matcher; token and
  refresh-token values stay hidden in failure output; (b) `identity-request` expands
  `{alias.userId|username|USERNAME}` and `{{remembered}}` in `fields` keys, and `check` refuses an
  unknown alias there as it does in values. Unit tests:
  `vam-e2e::identity::tests::login_fields_are_matched_on_the_answer`,
  `vam-e2e::identity::tests::fields_keys_expand_placeholders`.
  **Red for the right reason** (all class `product`):
  S1 when.0, S2 when.0 and S6 when.0: the `PUT /v1/me/display-name` answers 404 (no route) where
  200 is expected. S3 when.0: `POST /v1/users` answers 400 "unknown field `displayName`" where 200
  is expected. S4: the member's `PUT /v1/me/display-name` (the step after the policy) answers 404.
  S5 when.0: `vam users create … --display-name` exits non-zero with clap's unexpected-argument
  error. **Wrong reasons:** any failure at `given` (piece create, marketplace add), at put-draft,
  release, policy or install steps, a 401/403 on the PUT (credential), a 409 username clash on the
  create, class `scenario`/`harness`/`env` (a `check` refusal of `login.fields` or of a key
  placeholder means the runner part is missing), or S5 failing on the env var or `--host`.
  Checks: `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <W0 list>`,
  `cargo run -p vam-e2e -- check`.
  `Decide: NOW — proof 3 (AC0 exit), cost 1 (six YAML scenarios, two small runner fields), line AC0 exit.`
- [ ] **AC-0.1** (W1; AC-R1, R2, R3, R8 store side, R9): store in `users.rs`.
  `add_users_display_name_column` beside `:1384` (nullable TEXT, duplicate column ignored);
  `UserRecord.display_name: Option<String>`, `parse_user_row` and the three SELECT lists.
  One validator `validate_display_name(raw) -> Result<Option<String>, _>`: trim; empty → `None`;
  over 64 scalar values, any Cc, or the format characters O1 settles → `InvalidContract("display_name_invalid: …")`.
  One clash check (`username = ?1 COLLATE NOCASE AND user_id != ?2`, no filter on deactivated,
  seeded or `marketplace:` rows) → `InvalidContract("display_name_invalid: …")`. `set_display_name(user_id,
  Option<&str>)` checks and writes under one connection lock. Create: `create_managed_user_generated`
  takes `display_name: Option<&str>`, validated before the insert and written by the same INSERT in
  `insert_user_row`, the clash checked against every existing row under the same lock. Reverse rule
  (AC-R9) inside `ensure_username_available`: a username equal, ignoring ASCII case, to another row's
  `display_name` → `Conflict("username_matches_display_name: …")`; it covers `POST /v1/users` and
  `update_username` (`vamd --rename-user`) (O9). Unit tests:
  `vam-orchestrator::users::display_name_column_added_and_reads_null` (spec),
  `vam-orchestrator::users::rename_to_another_users_display_name_is_refused` (spec),
  `vam-orchestrator::users::display_name_is_trimmed_counted_and_checked` (64 multi-byte scalars
  pass, 65 fail, tab and NUL fail, the O1 format characters fail, blank stores NULL),
  `vam-orchestrator::users::display_name_may_not_equal_another_users_username` (other user in
  another case, deactivated user, `operator`, `local`, `marketplace:x`; own username and another
  user's display name pass),
  `vam-orchestrator::users::create_with_a_display_name_writes_it_in_the_same_insert` (invalid
  creates no row), `vam-orchestrator::users::create_with_a_username_equal_to_a_display_name_is_refused`.
  `Decide: NOW — proof 3 (AC0 exit; AC1 and AC3a need it), cost 2 (schema column), line AC0 exit.`
- [ ] **AC-0.2** (W1; AC-R18, and the contract fields of R4, R6, R8, R10, R13): proto, new field
  numbers only (O2): `UserAccount.display_name = 9`, `CreateUserRequest.display_name = 5`,
  `GetMeResponse.display_name = 11` (plain `string`, left out when empty); `message Person
  { string user_id = 1; string label = 2; string username = 3; }`; `owner` (`Person`) as
  `GetAgentResponse = 8`, `PlaybookRecord = 9`, `SkillRecord = 10`, `AgentRecord = 9`,
  `SkillPackageRecord = 15`; `PutMyDisplayNameRequest { string display_name = 1; }`,
  `PutUserDisplayNameRequest { string display_name = 1; }` (id from the path),
  `PutMyDisplayNameResponse { UserAccount user = 1; }`, `PutUserDisplayNameResponse { UserAccount
  user = 1; }`. Regenerate the baseline; add `owner: None` / `display_name` to every struct literal
  in the code map. `owner` stays unfilled (absent) until W2. Test:
  `vam-spec::conformance::test_protocol_compatibility` (existing) green.
  `Decide: NOW — proof 3, cost 2 (proto), line AC0 exit.`
- [ ] **AC-0.3** (W1; AC-R4, R5, R6, R7, R8 route side, R10): `PUT /v1/me/display-name` in
  `api/me.rs` (pattern `put_my_primary_agent`: key 400 → body → user row, else 403 "setting a
  display name needs a user account" → `set_display_name` → 200 `{user}`); no scope check (any
  session or personal key, as the primary-agent PUT); the App key refusal is the existing layer.
  `PUT /v1/users/{id}/display-name` in `api/users_admin.rs`: `authorize(…, "SetUserDisplayName",
  USERS_ADMIN_SCOPE)` 403 → key 400 → body → `reject_operator_user_admin_target` 403 → id starting
  `marketplace:` 404 → `get_user` by id only 404 → `set_display_name` → 200 `{user}`; a deactivated
  user may be named (O10). Register both in `api/mod.rs` beside `:139` and `:148`. `user_account`
  adds `display_name`; `get_me` adds it from the user row (none without a row); `create_user`
  passes `req.display_name`. Tests: `vam-orchestrator::api::auth::tests::an_app_key_cannot_set_a_display_name`
  (spec; stub router with `PUT /v1/me/display-name` and `PUT /v1/users/{id}/display-name`, 403 with
  `APP_KEY_REFUSAL`; it guards the allowlist, so it passes before the routes exist),
  `tests/me_tests.rs::put_my_display_name_sets_trims_and_clears`,
  `tests/me_tests.rs::put_my_display_name_needs_a_key_and_a_user_row`,
  `tests/me_tests.rs::get_me_shows_the_display_name_only_when_set`,
  `tests/api_tests.rs::admin_display_name_route_scopes_and_targets` (member 403, unknown 404,
  `marketplace:` 404, `operator` 403, no key 400, deactivated 200, and `displayName` on list,
  deactivate and both password answers). Read the scope and operator-guard lines as auth code.
  `Decide: NOW — proof 3, cost 2 (two new routes, owner-approved), line AC0 exit.`
- [ ] **AC-0.4** (W1; AC-R11): `IssuedSession.display_name: Option<String>` filled in
  `issue_session` from the `UserRecord`; `LoginResponse.display_name` with
  `skip_serializing_if = "Option::is_none"` (camelCase `displayName`); login and refresh both
  answer it. Test: `tests/login_tests.rs::login_and_refresh_answer_the_display_name` (absent when
  NULL). W1 also moves S4's and S6's `expectFail.step` to the step they now fail at (S4: pub's
  `requests.0.label` read; S6: the member's `owner` read), so `--all` keeps them red for the right
  reason (not a `then` edit). The PR flips AC-R1 to R11 and R18 to `Status: met` and S1 to S3 to `active`.
  `Decide: NOW — proof 3, cost 0, line AC0 exit.`
- [ ] **AC-0.5** (W2; AC-R12, R14): `AccessView.label` filled in `access_view_on`
  (`agent_access.rs:803-817`, display name else username, `None` with no user row);
  `AdminEntry.label` from `u.display_name` in the `list_admins_on` join (`:1079`);
  `request_json` and `admins_json` insert `label` right after `username`, exactly when `username`
  is present. `decidedBy`, `addedBy`, `updatedBy` untouched. Test:
  `vam-orchestrator::api::agent_access::tests::requests_and_admins_carry_the_label` (display name;
  username after a clear; no `label` with no user row).
  `Decide: NOW — proof 3 (AC3a access requests), cost 1, line AC0 exit.`
- [ ] **AC-0.6** (W2; AC-R13, R14): one person lookup in `users.rs` (O7): `person_on(conn,
  user_id) -> Option<Person>` (`None` for no row or a `marketplace:` id) and a batched form for
  lists; `attach_{agent,playbook,skill,skill_package}_owners` beside the origin attachers, called
  right after each of the six origin calls in the code map; `GetAgentResponse.owner` copied from
  the record at `api/mod.rs:740`. Publish and release answers per O3. Test:
  `vam-orchestrator::catalog::tests::records_carry_the_owner_person_except_marketplace_installs`
  (user owner, `local` owner of an empty-owner row, `marketplace:` owner none, unknown owner none,
  rename shows on the next read).
  `Decide: NOW — proof 3 (owner Q2), cost 1 (proto field from W1), line AC0 exit.`
- [ ] **AC-0.7** (W2; AC-R15, R16): `vam users create --display-name <name>` → `CreateUserRequest.display_name`;
  `format_users` adds a NAME column after USERNAME, blank when none; `vam users set-name <user-id>
  <name>` → `put_json("/v1/users/{id}/display-name", "vam.v1.PutUserDisplayNameRequest", …, None)`
  (fresh key), prints the answer as `create` does, `""` clears; a 400 prints the server message.
  Tests: `vam-cli::cmd::users::tests::users_table_shows_a_name_column`,
  `vam-cli::cmd::users::tests::set_name_takes_an_empty_name`,
  `vam-cli::http_error::tests::display_name_invalid_is_printed_as_sent`.
  `Decide: NOW — proof 2, cost 1, line AC0 exit.`
- [ ] **AC-0.8** (W2; AC-R17, and the flips): `docs/api/openapi.yaml`: both PUT routes (no scope
  for `/v1/me`, `users:admin` for the admin one, `Idempotency-Key`, 400 `display_name_invalid:`,
  403, 404), `displayName` on `UserAccount`, `GetMeResponse`, `CreateUserRequest`, `LoginResponse`,
  409 `username_matches_display_name:` on `POST /v1/users`, `label` on `AccessRequest` and
  `AgentAdmin`, `Person` (all three required), `owner` on the four record schemas that exist (O8);
  `npm run gen` in `sdk/typescript`; `e2e/docs-features.yaml` rows `login-refresh-logout-who-am-i`
  and `users-and-roles-deactivate-password-reset-publish` (surface text, S1 to S6 in `proves`);
  `getting-started/users-and-roles` gets a "Display names" section and S1 to S6 in `proves`. Test:
  `vam-spec/tests/openapi_yaml.rs::openapi_has_display_names_and_the_person_shape` (sibling
  pattern). The PR flips AC-R12 to R17 to `Status: met`, S4 to S6 to `active`, and adds the
  class A rows from O3 and O4 (and O1's wording) to the spec's changes table.
  `Decide: NOW — proof 2, cost 0, line AC0 exit.`

#### Waves

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Lane | Local check | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | AC-0.0 | none (S1 to S6 red, right reason) | none | vam | Sonnet 5.5 low | 60 min | approval | no | `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S-all>,<R-ac>` and `cargo run -p vam-e2e -- check` | `CI: scenarios=a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,a-display-name-that-breaks-the-rules-is-refused,an-org-admin-names-a-user-and-creates-one-with-a-name,an-access-request-shows-the-requesters-display-name,an-org-admin-names-users-from-the-cli,a-catalog-agent-shows-its-owners-display-name,new-user-gets-a-generated-id-it-cannot-choose,email-username-signs-in-in-any-letter-case,a-member-sets-their-assistant-and-sees-it-on-their-identity,an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member,an-agent-admin-names-other-admins-from-the-cli` | [x] | #309 |
| 1 | AC-0.1, 0.2, 0.3, 0.4 | S1, S2, S3 | AC-R1 to R11, R18 | vam | Sonnet 5.5 medium (schema column, proto and baseline, two new routes, crosses vam-spec, vam-orchestrator and vam-cli test literals; not high: scope and operator checks reuse the existing helpers and add no new boundary) | 120 min | 0 | no | `cargo run -p vam-spec --example generate_baseline`, then once before the push `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S1-S3>,<R-ac>` | `CI: scenarios=a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,a-display-name-that-breaks-the-rules-is-refused,an-org-admin-names-a-user-and-creates-one-with-a-name,new-user-gets-a-generated-id-it-cannot-choose,email-username-signs-in-in-any-letter-case,a-member-sets-their-assistant-and-sees-it-on-their-identity,an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member,an-agent-admin-names-other-admins-from-the-cli tests=workspace` | [x] | #311 |
| 2 | AC-0.5, 0.6, 0.7, 0.8 | S4, S5, S6 | AC-R12 to R17 | vam | Sonnet 5.5 medium (crosses vam-orchestrator, vam-cli, OpenAPI, SDK and docs; catalog read paths) | 120 min | 1 | no | once before the push `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S-all>,<R-ac>`, `cargo run -p vam-e2e -- check`, `npm run check:gen` in `sdk/typescript` | `CI: scenarios=a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,a-display-name-that-breaks-the-rules-is-refused,an-org-admin-names-a-user-and-creates-one-with-a-name,an-access-request-shows-the-requesters-display-name,an-org-admin-names-users-from-the-cli,a-catalog-agent-shows-its-owners-display-name,new-user-gets-a-generated-id-it-cannot-choose,email-username-signs-in-in-any-letter-case,a-member-sets-their-assistant-and-sees-it-on-their-identity,an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member,an-agent-admin-names-other-admins-from-the-cli` | [x] | #313 |

S-all = S1 to S6 ids; R-ac = the must-stay-green set. W1 changes `proto/` and `vam-spec` files, so
its fast tier runs the workspace tests whatever the line says (`tests=workspace` is written to
make that explicit). W2 touches no proto or vam-spec source (only `vam-spec/tests/`, which is a
vam-spec file and so also forces the workspace; drop the OpenAPI shape test if the orchestrator
prefers the affected-crates tier for W2). W0's runner change selects the crates `e2e/` selects.
Cost: three PRs, each pushed once when ready, fixes batched into one push, at most one re-run for
an infrastructure failure. Splitting W1 and W2 turns S1 to S3 green one CI run earlier and keeps
each session's context to one area (identity, then people fill and docs); folding them saves one
CI run (O12). The CLI rides in W2 because it needs W1's route and field and is too small for its
own wave. Tracker and spec flips ride in W1 and W2, not their own PRs.

#### Open questions (each with a default)

1. **Owner decision needed: which format characters AC-R2 refuses.** AC-R2 says "Unicode
   category Cc; see Q8"; Q8's accepted answer refuses "bidirectional overrides and isolates
   (U+202A–U+202E, U+2066–U+2069) and zero-width characters" too, but the requirement text was not
   updated and the set is not exact. Refusing all of Cf also refuses U+200D (emoji sequences such
   as family or flag emoji) and U+200C (needed in Persian and some Indic names). **Default for
   planning:** refuse every Cf character with the same 400 (the plain reading of "format characters
   (Cf)"), unless the owner picks the narrower list (U+200B–U+200F, U+202A–U+202E, U+2060–U+2069,
   U+FEFF). Either way W2 adds a spec-changes row so AC-R2 states the set. W1 cannot start its
   validator without the answer.
2. **Proto field numbers and types.** **Default:** as AC-0.2 (next free number in each message;
   plain `string display_name`, left out when empty; `owner` a message field, left out when unset).
3. **AC-R13 on write answers.** Its WHEN says "a catalog record … is returned", but its Contract
   line and the spec's `changed_routes` name only the reads; `POST /v1/skills/packages` and
   `…/release` also answer a `SkillPackageRecord`. **Default:** fill `owner` on the six reads only
   (where origins are attached today) and add a class A wording row aligning AC-R13's WHEN with its
   Contract line. If the orchestrator reads this as class B, it goes to the owner.
4. **Route name.** The spec's `GET /v1/skill-packages and its reads` is `/v1/skills/packages` and
   `/v1/skills/packages/{urn}`. **Default:** class A wording row in W2.
5. **Reading the login answer in e2e.** **Default:** the `login` step gains `fields` (W0). Without
   it S1's "fresh login shows displayName" cannot be asserted.
6. **Picking a list entry by a per-run id.** `GET /v1/users` and `GET /v1/agents` on a shared node
   hold many entries. **Default:** placeholders expand in `fields` keys (W0). Fallback: `contains`
   on the display-name literal, which is weaker.
7. **Where the person lookup lives.** **Default:** `crate::users::person_on` plus a batched form
   (one query per list), used by the catalog attachers; the access JSON reads `label` from its own
   join, since it is flat.
8. **OpenAPI for playbooks.** `PlaybookRecord` has no schema and `GET /v1/playbooks` is not
   documented. **Default:** document `owner` on the four record schemas that exist and add the
   gap to "Explicitly later"; adding the playbook list doc is out of AC0's contract.
9. **Where the AC-R9 check sits.** **Default:** inside `ensure_username_available`, so the create,
   the offline rename and the other create paths (seeds, headless bootstrap) all keep the rule; the
   bootstrap and seeds never meet a display name in practice.
10. **Check order on the admin PUT.** **Default:** scope 403, key 400, body, operator 403,
    `marketplace:` 404, unknown 404, then the name rules 400, as the password reset route.
11. **Moving S4 and S6 `expectFail` in W1.** **Default:** yes, in the W1 PR, so a run with `--all`
    stays honest; no `then` changes.
12. **Two build waves or one.** **Default:** two (above). One wave saves one CI run and one session
    start but turns nothing green earlier than W2 would, with a larger context throughout.

**Phase close:** S1 to S6 `active` and green in CI; spec `status: verified`; team checklist below
finalised from S1 to S6; release to `main` on the owner's word (AC3a may start once W1's JSON is
frozen and W2's `label`/`owner` land).

#### Team checklist (AC0)

Setup: deploy vamd and the `vam` CLI from `feat/ask-colleague`. On start vamd adds a nullable
`users.display_name` column (every user shows their username until named). No env vars. New
routes `PUT /v1/me/display-name` and `PUT /v1/users/{id}/display-name`; proto gains fields and
messages (additive); the SDK types are regenerated. An older vamd answers 404 to `vam users
set-name` and 400 to `vam users create --display-name`. You need an org admin, a publisher and a member.

1. Org admin: `vam users create --username <u> --role member --password-from-env PW --display-name "Test Person"`. **See:** the user with `displayName` "Test Person".
2. Org admin: `vam users ls`. **See:** a NAME column with "Test Person"; users never named show a blank NAME.
3. Org admin: `vam users set-name <that user id> "Renamed Person"`, then `vam users ls`. **See:** "Renamed Person".
4. Org admin: `vam users set-name <id> "<another user's username in capitals>"`. **See:** refused, `display_name_invalid:`.
5. Member (curl, with an `Idempotency-Key`): `PUT /v1/me/display-name {"displayName":"  My Name  "}`. **See:** `displayName` "My Name"; `GET /v1/me` and a fresh `POST /v1/login` show it.
6. Member asks for access to an agent that needs approval; that agent's admin calls `GET /v1/access-requests`. **See:** the entry's `label` is "My Name".
7. Publisher names themselves and releases an agent; member calls `GET /v1/agents/<urn>`. **See:** `owner` with the publisher's `userId`, `label`, `username`. A marketplace-installed agent shows no `owner`.
8. Member: `PUT /v1/me/display-name {"displayName":""}`. **See:** `displayName` gone from `/v1/me`; the access-request `label` is now the username.

Report: "AC0 pass", or the step number with the CLI output, the curl answer or a screenshot.

### Phase AC1 — Tag and send

**Goal:** a person finds a colleague by name and tags her; their assistant asks her through
`ask_person` once the person approves the exact text on a card; vamd stores the request, opens a
"Request from …" thread on her primary assistant, notifies her, fences the request into her first
task there, and shows the asker a `vam.request` card and a receipt line.  
**Depends on:** AC0 merged into `feat/ask-colleague` (PR 311 and `claude/ac0-w2`: `users::person_on`
/ `persons_on`, proto `Person`, `display_name`); lane at a6b3ed9.  
**Spec:** `spec/features/ask-colleague/1-tag-and-send.md` (approved 2026-12-07; AC-R19 to AC-R42;
Decisions 1 to 9).  
**Plan:** not approved (breakdown below).  
**Exit:** S1 to S7 `active` and green in CI; the unit tests named below green; every AC-R
`Status: met`; the must-stay-green set green.

#### Code map (verified on `origin/feat/ask-colleague` at a6b3ed9; AC0 helpers on `origin/claude/ac0-w2` at a2eaafc)

Every spec line ref holds (within three lines) unless noted.

- **Pattern to copy: `delegate_run`.** `delegation.rs`: opt-in `offers` `:304-320` (allow **or** ask;
  `ask_person` takes ask only), `session_opted_in` `:323`, `catalog_entry` `:332`, typed error
  `refuse` `:471` (`<code>: <advice>`), checks `check_with_limit` `:554-610` (run source via
  `run_source`, shared App via `run_shared_app_id`, stored caller → live caller, `app_id` refusal at
  `:606`), env limit read once `:263-298` (warn at start from `bin/vamd.rs:638`), card `emit_card`
  `:1772`, receipt facts `receipt_facts` `:1648`, thread origin `origin_json` `:1890-1918` (kind only
  unless `sub_agent`), digest `request_digest` `:129`. Wiring: host tool branch `host_tools.rs:885-910`,
  session catalog `manager.rs:1395-1396`, PEP catalog `security.rs:5524`, host tool with no skill gets a
  target via `PLAYBOOK_CONTROL_TOOLS` `session_targets.rs:33-42`, opt-in deny `session_targets.rs:303-313`,
  approval text branch `workflow.rs:954-957`, reserved run input `run_context.rs:49`, input written at
  start `api/run_start.rs:681-692`.
- **Forced card (AC-R33).** Cedar's generic suspend `security.rs:1590-1660` stamps the session target
  (`always_offered`), so it may offer "always". The custom-suspend gates are the model:
  `gate_start_playbook` `:2302` (plan → deny with the model's message, or allow when a one-time grant
  for this exact digest exists, else `register_hitl_suspend_custom` with `locked_reason`),
  `gate_ask_user` `:2395`, `gate_propose_change` `:2451`. They run only `if outcome.is_allowed()`
  (`:1667-1700`); with a rule of `ask` Cedar answers Suspend, so the `ask_person` gate must sit **before**
  the generic suspend. Grants are per session, tool and args digest (`hitl_grants`,
  `workflow.rs:1737-1752`), read at `security.rs:1452`.
- **Runs, inbox, steer.** `create_run` `api/mod.rs:1549`, body parsed `:1564`; one start path
  `start_run` `api/run_start.rs:312` (queued starts call it from `api/queue.rs:115`; children and reports
  from `api/delegate_start.rs:37`, `:102`); `runs.source` written `:707-717` (NULL for a person,
  `RunCaller.source` `:110`); `app_id` on `RunCaller` `:93` (App keys may `POST /v1/runs`: allowlist
  row at `api/auth.rs:223-224`, so AC-R23 is a handler check). Live-task admit `api/inbox.rs:488-499`
  (prompt only; `foreign_input` `:236`). `run_inbox` columns `inbox_store.rs:31-46` (`text` `:37`;
  `log_record_id` `:45` is never written). Steers reach the guest as `{seq, text}` in
  `handle_pull_inbox` `inbox.rs:42-70`; "is this steer in the log" matches logged user text
  `steers_in_log` `:364-388`; task-end steers become a queued run `merged_task` `:440-512`.
  Add-column pattern for `runs`: `catalog.rs:896-911`.
- **Primary agent and Spaces.** `resolve_primary(store, user, org_admin)` `primary_agent.rs:113-146`
  (read-only `default_space_id` `:57-71`); `default_space` `spaces.rs:449` (`default_space_in`, creates);
  `spaces_conn` is the store's one connection (`:412-418`), so AC-R34's single transaction is possible.
  `OriginKind` `:157-196` (`parse_strict` refuses `request` today; test
  `origin_kind_checked_in_the_store_path` `:1472-1494` asserts that and must change);
  `created_via` CHECK `:283` (`run`, `grant`, `api`); `create_sub_agent_thread_in` `:926-959` is the
  pattern for a request thread on a held connection.
- **Thread reads.** Thread detail `origin` `api/threads.rs:542`, `thread_origin_json` `:577`; Space read
  `api/spaces.rs:132`; run-less rows listed `api/threads.rs:468-474`; messages read `:665-760`, authors
  applied at read time by `(seq, run)` through `agent_authors` (`delegation/report.rs:1235`): the
  pattern for `mentions [person]`. Thread-log records come from the model exchange
  (`thread_recorder.rs`), with no link from a record to an inbox row.
- **Fence.** `neutralise` `delegation/report.rs:168`.
- **Notifications.** `Kind` and `Kind::ALL` `notifications.rs:47-86` (17 kinds; design's
  `notification_prefs.rs:300` is a test list, design drift only); `render` `:174-218`; per-recipient
  record on a transaction `record_access_requested` `:672-723` (pattern); `to_json` `:1512`;
  `get_one` attaches text for decision kinds only `api/notifications.rs:134-176`.
- **Rate limit.** Per-user always-on limiter `PasswordAttemptLimiter` `api/rate_limit.rs:180-230`;
  429 writer `refuse` `:409`; reason header constants `:31-36`.
- **App key narrowing.** Allowlist `api/auth.rs:156` (11 rows), layer `:325-340`; test module stub
  router pattern as AC0. `GET /v1/people` gets no row.
- **Release.** `release_agent_wildcard` `api/catalog_release.rs:35-86`; the check goes before
  `release_agent_with_meta` (`:63`). There is no crate-root `catalog_release` module.
- **Receipt.** `delegations` block `receipt.rs:942-958`, facts `DelegationFacts` `:317`, filled `:472`.
- **Jig.** `spec/jig/builtins/delegation.json` (shape to copy); registration `vam-spec/src/jig.rs:31`,
  `:43`, `:217`; host-only check `vam-spec/src/jig/tests.rs:729`; `SHOW_JIGS`
  `vam-spec/src/outbox.rs:62`.
- **Guest runtime** (`vam-runtime`): `delegate_run_tool_spec` and the `delegate_agents` input
  `skills.rs:554-640` (spec cites `:554-597`, holds), tool list `:710-712`, input read at task start
  `agent.rs:54-55`. No builtin-name allowlist in `vam-spec`: `builtin:ask_person` parses today.
- **Users (AC0).** `person_on` / `persons_on` (`users.rs:1681-1721` on `claude/ac0-w2`; `None` only for
  an unknown id or `marketplace:`; deactivated users still resolve); `OPERATOR_USER_ID` `:32`,
  `LOCAL_USER_ID` `:37`; generated ids `usr_` + 26 `[a-z2-7]` `:41-58`.
- **Proto.** `CreateRunRequest` `orchestrator.proto:998-1008` (last field 4). Struct literals to touch:
  7 in `vam-cli/src/cmd/run.rs`, `vam-cli/tests/cli_tests.rs`, `gateway.rs`, `api/queue.rs`,
  `api/delegate_start.rs` (2), `tests/api_tests.rs`. Baseline as AC0.
- **CLI.** `vam-cli/src/cmd/run.rs:477-482` builds `CreateRunRequest`; no `people` command.
- **OpenAPI and docs.** `/v1/runs` `openapi.yaml:4374`, `ThreadOrigin` `:5692`, `CreateRunRequest`
  `:7665`; `docs/src/content/docs/orchestrator/notifications.md`; receipt fields table
  `docs/src/content/docs/security/run-receipt.md:107`.
- **e2e runner.** Mock tool args take `{{last:<prefix>}}` (`vam-inference/src/mock_script.rs:759-813`):
  `{{last:usr_}}` picks the newest user id in the messages, i.e. the host line's id. A scripted call
  to a tool the product does not offer is class `product` (`vam-e2e/src/engine.rs:1061-1066`), so a
  W0 call to `ask_person` fails for the right reason. `send` `steer.rs:16-26` and `chat`
  `scenario.rs:686-727` have no `mentions`; `thread: { id }` takes only `latest` (`:672-674`); identity
  placeholders `{alias.userId|username|USERNAME}` expand only in `identity-request`, `cli` and node
  scripts (`identity.rs:606-660`), not in `chat` text or `expect`; `{tag}` exists only in piece
  usernames (`identity.rs:1023`). `expect: { refused, contains }`, `approval … fields: { alwaysOffered }`,
  `notifications: {…, absent, as}`, `runs: { count }` and `thread-records: { contains, max }` exist.
  Scenarios run one at a time; a node default assistant is cleared at teardown (README :478).
- **CI.** As AC0: `proto/`, `vam-spec` and `vam-security` force workspace tests; `crates/vam-runtime`
  is a VM path (`scripts/ci/plan.sh:44-45`); the fast tier runs the lane only with `lane=yes`. A
  `CI:` line takes at most 20 scenario ids.

#### Scenario delta (design/scenarios.md §9)

All seven new, layer `process`, `needs: process`, ids verbatim from the spec. One new world piece:
`agent-that-asks-colleagues` (released; rules `builtin:run: allow`, `builtin:ask_person: ask`;
instructions "ask the tagged person with ask_person when asked, then end the turn"). Org pieces reused:
`org-member` (asker), `org-member-email` (ada), `org-member-name-not-a-slug-other` (bob),
`org-member-name-not-a-slug` (cy), `org-member-same-local-part-north` (nora, never picks an
assistant), `org-member-same-local-part-south`, `org-administrator` (deactivates). The recipients'
assistant is `agent-plain`, picked with `PUT /v1/me/primary-agent`. People-list strings are unique per
run (O6): the spec's `?q=ra` / `?q=ad` / `?q=bo` become a per-run display-name word and the expanded
usernames; `?q=n` stays literal.

| # | Scenario | Change | Proves | Given | Why / authoring notes for W0 |
|---|---|---|---|---|---|
| S1 | `a-member-finds-colleagues-by-name-to-tag` | new | AC-R19, R20 | `org-administrator` as `admin`, ada, bob, cy, `agent-plain` | ada puts display name `"Ada Rao{tag}"` (200, AC0) and picks `agent-plain`; cy puts `"Rao{tag} Cy"`; admin deactivates cy; bob `GET /v1/people?q=rao{tag}` → 200, `people.0.userId: "{ada.userId}"`, `.label`, `.username`, `.hasAssistant: true`, `lacks` cy's id; `?q={ada.USERNAME}` → ada (case and username prefix); `?q={bob.username}` → `people` empty (never the caller); `?q=n` → 400; 65-character `q` → 400. Red at the first people call (404) |
| S2 | `a-tag-that-is-not-a-colleague-is-refused` | new | AC-R22 | asker, five members, `admin`, `agent-that-asks-colleagues` | `chat … mentions: ["usr_" + 26 × "a"], refused: true` then `expect: { refused: true, contains: "mention_invalid:" }`; the same for `"{asker.userId}"`, five members, and (after admin deactivates one) the deactivated one; `runs: { count: 0 }`. Red at when.1: today 400 "unknown field `mentions`" lacks `mention_invalid:` |
| S3 | `the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread` | new | AC-R24 to R27, R32 (duplicate), R33 to R39 | asker, ada, `agent-that-asks-colleagues`, `agent-plain` | ada picks `agent-plain`; asker chats with `mentions: ["{ada.userId}"]`; mock `ask_person {toUserId: "{{last:usr_}}", message: …}`; `expect: { approval: pending, tool: ask_person, fields: { approvalMessage: { contains: ["To ", "@{ada.username}", <message>] }, alwaysOffered: false } }`; approve; tool answer `contains: open`; mock calls the identical `ask_person` again → same `requestId`, no second card; `outbox.card` `data.jig: vam.request`, `data.data.state: open`; receipt `requests.0.toUserId`, `.messageDigest`, `requests.1` absent, no text; asker's message `mentions.0.userId`, `.label`; ada: `notifications: { kind: request.received, as: ada, count: 1 }`, title contains "Request from", detail attaches the text (identity-request, remember id, threadId, spaceId); thread detail `origin.kind: request`, `origin.fromUser.userId`, `request.requestId`, `request.state: open`, `lacks` the asker's Space and thread ids; ada chats into that thread (`thread: { id: "{{rq_thread}}", space: "{{rq_space}}" }`) → first user message `contains: "<vam:request"`; a second task there → `thread-records … contains: "<vam:request", max: 1`. Red at the asker's chat (400 unknown field) |
| S4 | `a-denied-request-sends-nothing` | new | AC-R33, R37 (absence) | asker, ada, both agents | tag, card, `deny`; `notifications: { kind: request.received, as: ada, absent: true }`; ada's `GET /v1/spaces` holds no `request` origin. Red at the chat |
| S5 | `the-assistant-cannot-ask-someone-who-was-not-tagged` | new | AC-R30, R33 (no card) | asker, ada, both agents | chat without mentions, text carries `{ada.userId}`; tool answer `contains: recipient_not_mentioned`, no approval; then a task that tags ada (card, deny) and a later task in the same thread that does not → `recipient_not_mentioned`, no card. Red at the first chat: `ask_person` not offered (class product) |
| S6 | `a-tag-sent-to-a-busy-assistant-counts-in-that-task` | new | AC-R24, R25, R30 | asker, ada, bob, both agents | chat `wait: false`, slow `run`; `send` (steer) with `mentions: ["{ada.userId}"]` and `send` `mode: queue` with `mentions: ["{bob.userId}"]` while it sleeps; first task asks ada → card (deny); queued task asks bob → card (deny). Red at the steer (400 unknown field) |
| S7 | `a-colleague-with-no-assistant-cannot-be-asked` | new | AC-R20 (`hasAssistant: false`), R30, R33 | asker, nora, `agent-that-asks-colleagues` | asker `GET /v1/people?q={nora.username}` → `hasAssistant: false`; tag nora, ask → `recipient_no_assistant`, no card. Red at the people call (404) |

Unit-test proven, no scenario (spec Proves lines): AC-R19 App key, R21, R22 queued or steered refusal,
R23, R27 schema, R28, R29, R30 `recipient_not_found`, R31, R32 limits, R40 (compatibility test),
R42 (CLI tests). AC-R41 is docs, read in review plus the OpenAPI shape test.

**Must stay green** (all exist and are `active`): `the-assistant-hands-work-to-another-agent-and-reports-back`,
`a-delegated-agent-cannot-delegate-again`, `a-scheduled-assistant-hands-work-off-and-reports-back`,
`a-person-thread-reads-as-person-origin`, `a-persons-message-reads-as-theirs`,
`queued-message-runs-after-the-task`, `steer-changes-the-running-task`,
`notifications-are-never-shown-to-another-user`,
`a-member-sets-their-assistant-and-sees-it-on-their-identity`,
`a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` (call this set **R-ac1**), and
AC0's six (**R-ac0**). R-ac1 plus S1 to S7 is 17 ids; each wave adds the three most relevant others
and runs the rest of R-ac0 locally (O7).

**Benchmark delta:** none. AC1 adds a person-to-person path, not agent behaviour on a benchmark task;
no line in `design/benchmark.md` §1 moves and no baseline run is spent.

#### Items

- [ ] **AC-1.0** (W0, scenarios and runner; sets up the proof of AC-R20 to R39; no requirement flips):
  S1 to S7 as `status: pending` with `expectFail: { step: when.N, class: product }`, tags from the
  existing list (`members`, `delegation`, `approval`, `chat`), `guards` on the files the items below
  change; world piece `agent-that-asks-colleagues`. Runner (`vam-e2e`, `e2e/README.md`):
  (a) `chat.mentions` and `send.mentions`: a list of strings, placeholders expanded, sent as
  `mentions: [{userId}]` on `POST /v1/runs`; `check` refuses an unknown alias;
  (b) `{alias.userId|username|USERNAME}` expand in `chat` and `send` text and in `expect` matcher
  values (`approval`, `thread`, `thread-records`, `thread-info`, `receipt`, `notifications` fields),
  and `{tag}` (the scenario's existing per-run tag) in `identity-request` path, body and fields and in
  chat text; (c) `chat.thread: { id: "{{var}}", space: "{{var}}" }` writes into a remembered thread
  (one vamd opened). Unit tests: `vam-e2e::engine::tests::chat_and_send_mentions_are_sent_as_user_ids`,
  `vam-e2e::identity::tests::alias_and_tag_placeholders_expand_in_chat_and_expect`,
  `vam-e2e::scenario::tests::thread_by_remembered_id_parses`.
  **Red for the right reason** (all class `product`): S1 and S7 at the first `GET /v1/people` (404
  where 200 is expected); S2 at its first `expect: { refused, contains: "mention_invalid:" }` (today's
  400 says "unknown field"); S3, S4 at the asker's chat and S6 at the steer (400 unknown field
  `mentions` where a run or 200 is expected); S5 at its first chat (the mock calls `ask_person`, which
  is not offered: `tool_not_offered`). **Wrong reasons:** any failure at `given` (piece create,
  release), at AC0's display-name PUT (AC0 not merged), at the primary-agent PUT or the deactivate
  call, a 401/403 on a chat, class `scenario` (mock found no rule) or `harness` (a `check` refusal of
  `mentions`, a placeholder or `thread.id` means the runner part is missing).
  Checks: `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <W0 list>`,
  `cargo run -p vam-e2e -- check`.
  `Decide: NOW — proof 3 (AC1 exit), cost 1 (seven YAML scenarios, one piece, three runner fields), line AC1 exit.`
- [ ] **AC-1.1** (W1; AC-R40, R24 columns, and the stores AC-R34 and R37 write into): proto
  `message Mention { string user_id = 1; }`, `CreateRunRequest.repeated Mention mentions = 5`; baseline;
  the seven struct literals. Nullable JSON `runs.mentions` and `run_inbox.mentions`, added at start.
  `requests` table with every design §3 column (O3), `rq_` ids; `threads.origin_request_id`;
  `OriginKind::Request` (`request`), the store test at `spaces.rs:1472` updated;
  `create_request_thread_in(conn, owner, space, label, request_id)` (created_via `run`, O5).
  `Kind::RequestReceived` (`request.received`, action, verb `open`) in `Kind::ALL` and the preferences,
  and `record_request_received(tx, …)`: target the request thread, subject the request id, stored
  title and body host text without the message; not a decision kind. Tests:
  `vam-orchestrator::inbox_store::mentions_columns_added_and_read_null` (spec),
  `vam-orchestrator::spaces::tests::a_request_thread_stores_its_origin_and_request_id`,
  `vam-orchestrator::notifications::tests::request_received_is_recorded_without_the_message`,
  `tests/me_tests.rs::notification_prefs_accept_request_received`,
  `vam-spec::conformance::test_protocol_compatibility` (existing).
  `Decide: NOW — proof 3 (AC1 exit; AC2 builds on the table), cost 2 (proto field, schema), line AC1 exit.`
- [ ] **AC-1.2** (W1; AC-R19, R20, R21): `GET /v1/people` in a new `api/people.rs`, registered in
  `api/mod.rs`: `authorize(…, "ListPeople", "runs:write")` 403 → per-user limiter (60 a minute,
  `VAMD_PEOPLE_PER_MINUTE`, invalid → default with a warning at start; 429 through `rate_limit::refuse`
  with a new reason value) → `q` trimmed, 2 to 64 characters else 400 → candidates: active, not the
  caller, not `operator` or `local`, not `marketplace:%`; username starts with `q`, or any
  white-space word of the display name starts with `q`, ignoring case (SQL prefilter with `LIKE … ESCAPE`
  so `%` and `_` in `q` are literal, final match in Rust); order by label then username; at most 5;
  each as `users::person_on` plus `hasAssistant` from `resolve_primary(store, id, <their admin flag>)`.
  JSON only (no proto message). Tests: `vam-orchestrator::api::auth::tests::an_app_key_cannot_list_people`
  (spec), `vam-orchestrator::api::people::tests::people_list_is_rate_limited_per_user` (spec),
  `tests/api_tests.rs::people_list_matches_words_and_usernames_and_leaves_out_who_it_must` (caller,
  deactivated, `operator`, `local`, `marketplace:x`, case, `%`/`_` literal, cap 5, order,
  `hasAssistant` true and false), `tests/api_tests.rs::people_list_needs_runs_write_and_a_valid_q`.
  Read the filter and scope lines as access code.
  `Decide: NOW — proof 3, cost 2 (new route, owner-approved), line AC1 exit.`
- [ ] **AC-1.3** (W1; AC-R22, R23, R24): in `create_run` (`api/mod.rs:1564`), before any start, queue
  or steer: non-empty `mentions` from an App key → 403; each entry unknown, deactivated, the caller,
  `operator`/`local` or `marketplace:`, or more than `VAMD_MAX_MENTIONS_PER_MESSAGE` (default 4) →
  one 400 `mention_invalid: …`; de-duplicate; carry them into `start_run` (write `runs.mentions`) and
  into the live-task admit (write `run_inbox.mentions` on the steer or queue row). The queue starter
  (`api/queue.rs:115`) copies a queued row's mentions into the run it starts, without re-checking
  (O4); `merged_task` carries the union of its steers' mentions (O4). Child and report starts carry
  none. Tests: `vam-orchestrator::api::run_start::tests::invalid_mentions_on_a_live_task_queue_and_steer_nothing`
  (spec), `vam-orchestrator::api::run_start::tests::an_app_key_cannot_mention` (spec),
  `vam-orchestrator::inbox_store::queued_message_mentions_copy_to_the_started_run` (spec),
  `tests/api_tests.rs::mentions_are_checked_in_one_message_and_stored_deduplicated`.
  `Decide: NOW — proof 3, cost 1 (fields from AC-1.1), line AC1 exit.`
- [ ] **AC-1.4** (W1; AC-R25, R26): at task start append one host line per person after the person's
  text, `[vam: mentioned {label} (@{username}), user id {id}]`, names through `neutralise`; run input
  `mentioned_people` (JSON `[person]`) written by the host and added to the reserved inputs
  (`run_context.rs:49`), so a client-sent value is replaced. A steered message with mentions is handed
  to the guest with its host line (`handle_pull_inbox`), `run_inbox.text` keeps the person's text, and
  `steers_in_log` compares against the delivered form (O9). Messages read: `mentions [person]` on the
  run's first user message (from `runs.mentions`) and on steered messages (from `run_inbox.mentions`,
  matched as `steers_in_log` does), labels from `persons_on` when the response is built, in the
  `agent_authors` read-time style (O2). Tests:
  `vam-orchestrator::api::run_start::tests::mentions_reach_the_prompt_and_the_run_input`,
  `vam-orchestrator::inbox::tests::a_steered_mention_is_delivered_with_its_host_line_and_found_in_the_log`,
  `vam-orchestrator::api::threads::author_tests::mentions_read_as_people_on_the_persons_messages`.
  `Decide: NOW — proof 3, cost 1, line AC1 exit.`
- [ ] **AC-1.5** (W1; AC-R42): `vam people <q>` (new `cmd/people.rs`, prints LABEL, USERNAME,
  ASSISTANT yes/no) and a repeatable `vam run --mention <user-id>`. Tests (spec names at their real
  paths): `vam-cli::cmd::people::tests::people_prints_matches`,
  `vam-cli::cmd::run::tests::mention_flag_is_repeatable_and_sent_as_mentions`. W1 moves the
  `expectFail.step` of S3, S4, S6, S7 to the step they now fail at (the `ask_person` call, not offered;
  no `then` edit). The PR flips AC-R19 to R26, R40, R42 to `met` and S1, S2 to `active`.
  `Decide: NOW — proof 2, cost 1, line AC1 exit.`
- [ ] **AC-1.6** (W2; AC-R27): guest: `ask_person_tool_spec(&[MentionedPerson])` beside
  `delegate_run_tool_spec` (host exec, `toUserId`, `message` at most 4 KiB, tagged people listed as a
  hint and an `enum`), `mentioned_people` read at task start (`agent.rs:54`), pushed in the tool list.
  vamd: new `ask_person.rs` with `offers` = a rule naming exactly `builtin:ask_person` with decision
  **ask** (allow, a default or a wildcard never offers it); wired as `delegate_run` is in
  `session_targets.rs`, `manager.rs`, `security.rs:5524`, `host_tools.rs`. Tests:
  `vam-orchestrator::ask_person::tests::offered_only_with_an_exact_ask_rule` (spec),
  `vam-runtime::skills::tests::ask_person_schema_lists_mentioned_people_as_a_hint` (spec).
  `Decide: NOW — proof 3, cost 3 (guest path) → kept whole: the tool cannot exist without its schema; one wave.`
- [ ] **AC-1.7** (W2; AC-R28): `release_agent_wildcard` reads the version being released and answers
  400 when any tools rule gives `builtin:ask_person` the decision `allow`, before
  `release_agent_with_meta`. Test: `vam-orchestrator::api::catalog_release::tests::allow_on_ask_person_is_refused`
  (spec names `catalog_release::…`; O10).
  `Decide: NOW — proof 3, cost 0, line AC1 exit.`
- [ ] **AC-1.8** (W2; AC-R29 to R33): `ask_person::check(store, run_id, args)`, in the spec's order:
  `runs.source` not NULL → `request_not_from_person:`; shared App run or stored caller with an App key
  → `request_from_app:` (live caller re-read as in `delegation.rs:589-608`); `toUserId` not in the
  task's mentions (`runs.mentions` ∪ delivered `run_inbox.mentions` of this run) →
  `recipient_not_mentioned:` with "ask the person to tag them again"; not active →
  `recipient_not_found:`; `resolve_primary` none → `recipient_no_assistant:`; `message` empty after
  trim or over 4 KiB → typed error; same sender, recipient and digest within 24 hours → the first
  request (no refusal); then 4 a task, 20 a day per sender, 3 open per pair → `request_limit:`
  (`VAMD_MAX_REQUESTS_PER_TASK`, `…_PER_DAY`, `VAMD_MAX_OPEN_REQUESTS_PER_PAIR`; read once, warn at
  start). `gate_ask_person` in `security.rs`, before the generic Cedar suspend (O1): a refusal denies
  with the typed text and no card; a duplicate passes with no card; otherwise a one-time grant for
  this exact digest allows (the call resumed after Allow), else `register_hitl_suspend_custom` with
  the message "To {label} (@{username})" and the exact text, names neutralised, and a `locked_reason`
  (no "always", no remembered allow); a Cedar deny stays a deny (O1). Nothing is stored before Allow.
  Tests (spec): `vam-orchestrator::ask_person::tests::refused_in_sourced_runs`,
  `…::refused_in_app_runs`, `…::deactivated_recipient_is_not_found`, `…::message_is_checked`,
  `…::duplicate_returns_the_first`, `…::limits_read_the_env_overrides`,
  `…::card_has_no_always_choice_whatever_the_policy`; plus
  `vam-orchestrator::security::tests::an_ask_person_refusal_shows_no_card` and
  `…::an_always_decision_on_an_ask_person_card_is_not_kept`. Read the whole gate as auth code.
  `Decide: NOW — proof 3, cost 2 (new trust decision on existing PEP), line AC1 exit.`
- [ ] **AC-1.9** (W2; AC-R34, R38, R39): `ask_person::run` from the `host_tools.rs` branch re-runs
  `check` (AC-R33's re-check), answers a duplicate with the first request, replays by call id as
  `delegate_run` does, then in one transaction on the store connection: `requests` row (`state open`,
  `message_digest` = `sha256:` of `message`, asker's run, Space and thread); recipient's primary Space
  from `resolve_primary`, else `default_space_in` for that agent; `create_request_thread_in` with
  label "Request from {asker label}"; `record_request_received`. No run starts. Answer
  `{requestId, to: person, state: "open", note}` (note: end the turn). `spec/jig/builtins/request.json`
  (`vam.request`: label, username, 140-character excerpt, state, direction `sent`/`received`,
  `requestId`, `card_id`; no action, empty result, not in `SHOW_JIGS`; no recipient ids), registered in
  `vam-spec/src/jig.rs`, emitted on the asking run with `card_id` the request id and state `open`.
  Receipt `requests [{requestId, toUserId, messageDigest}]` beside `delegations`. W2 moves S3's
  `expectFail.step` to ada's first read (notification title or thread origin). The PR flips AC-R27 to
  R34, R38, R39 to `met` and S4 to S7 to `active`. Tests:
  `vam-orchestrator::ask_person::tests::request_thread_and_notification_in_one_step` (spec; also: a
  recipient with no default Space gets one; a failed step stores none of the four),
  `vam-spec::jig::tests::request_builtin_is_display_only` (spec),
  `vam-orchestrator::receipt::tests::asking_run_lists_requests_ids_and_digests_only`.
  `Decide: NOW — proof 3, cost 2, line AC1 exit.`
- [ ] **AC-1.10** (W3; AC-R35): `origin_json` gives `{kind: request, fromUser: person}` (person read
  from `requests.from_user_id` by `origin_request_id`); thread detail adds
  `request {requestId, from: person, message, state, createdAt}`; Space read the same `origin`; never
  the asker's Space, thread or run ids. Test:
  `vam-orchestrator::api::threads::origin_tests::a_request_thread_reads_its_request_and_never_the_askers_ids`.
  `Decide: NOW — proof 3 (AC3b reads it), cost 1, line AC1 exit.`
- [ ] **AC-1.11** (W3; AC-R36): in `start_run` (so a queued first message gets it too), when the
  thread's `origin_kind` is `request` and no earlier run used that thread, put before her text
  `<vam:request from="{label} (@{username})" request="{id}" sent="{RFC 3339 UTC}">`, the line
  "Written by {asker}'s assistant and approved by {asker}, not checked by VAM:", the message and
  `</vam:request>`, names and text through `neutralise`. Test:
  `vam-orchestrator::api::run_start::tests::the_first_task_in_a_request_thread_gets_the_fence_once`
  (a forged `</vam:request>` in the text and in a name is neutralised; the second task has none).
  `Decide: NOW — proof 3, cost 1, line AC1 exit.`
- [ ] **AC-1.12** (W3; AC-R37 reads): list and detail render the title "Request from {label}" from the
  asker's id when read; only `GET /v1/notifications/{id}` attaches the message for `request.received`,
  labelled as the fence is (O8). Test:
  `vam-orchestrator::api::notifications::tests::request_received_title_is_rendered_and_only_the_detail_attaches_the_text`
  (rename shows on the next read).
  `Decide: NOW — proof 3, cost 1, line AC1 exit.`
- [ ] **AC-1.13** (W3; AC-R41, and the flips): `docs/api/openapi.yaml`: `GET /v1/people` (200 `Person`
  plus `hasAssistant`, 400, 403, 429), `mentions` on `CreateRunRequest`, 400 `mention_invalid:` and 403
  on `POST /v1/runs`, `request` in `ThreadOrigin.kind` with `fromUser`, `ThreadRequest`, `mentions` on
  messages, the release 400, `request.received`; `npm run gen` in `sdk/typescript`; `request.received`
  on `orchestrator/notifications.md`; the `requests` row on `security/run-receipt.md` (O11). Test:
  `vam-spec/tests/openapi_yaml.rs::openapi_has_people_mentions_and_request_threads`. The PR flips
  AC-R35 to R37 and R41 to `met`, S3 to `active`, the spec to `status: verified` at phase close, and
  adds the class A rows from O2, O10.
  `Decide: NOW — proof 2, cost 0, line AC1 exit.`

#### Waves

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Lane | Local check | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | AC-1.0 | none (S1 to S7 red, right reason) | none | vam | Sonnet 5.5 low | 90 min | AC0 merged, approval | no | `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S-all>,<R-ac1>` and `cargo run -p vam-e2e -- check` | `CI: scenarios=a-member-finds-colleagues-by-name-to-tag,a-tag-that-is-not-a-colleague-is-refused,the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread,a-denied-request-sends-nothing,the-assistant-cannot-ask-someone-who-was-not-tagged,a-tag-sent-to-a-busy-assistant-counts-in-that-task,a-colleague-with-no-assistant-cannot-be-asked,the-assistant-hands-work-to-another-agent-and-reports-back,a-delegated-agent-cannot-delegate-again,a-scheduled-assistant-hands-work-off-and-reports-back,a-person-thread-reads-as-person-origin,a-persons-message-reads-as-theirs,queued-message-runs-after-the-task,steer-changes-the-running-task,notifications-are-never-shown-to-another-user,a-member-sets-their-assistant-and-sees-it-on-their-identity,a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick,a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,a-display-name-that-breaks-the-rules-is-refused,an-org-admin-names-a-user-and-creates-one-with-a-name` | [ ] | |
| 1 | AC-1.1 to 1.5 | S1, S2 | AC-R19 to R26, R40, R42 | vam | Sonnet 5.5 medium (proto and baseline, three schema changes, a new route, the start and inbox paths; crosses vam-spec, vam-orchestrator, vam-cli) | 150 min | AC0 merged; may be built beside W0, pushed after W0 merges | no | `cargo run -p vam-spec --example generate_baseline`, then once before the push `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S-all>,<R-ac1>` | `CI: scenarios=a-member-finds-colleagues-by-name-to-tag,a-tag-that-is-not-a-colleague-is-refused,the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread,a-denied-request-sends-nothing,the-assistant-cannot-ask-someone-who-was-not-tagged,a-tag-sent-to-a-busy-assistant-counts-in-that-task,a-colleague-with-no-assistant-cannot-be-asked,the-assistant-hands-work-to-another-agent-and-reports-back,a-delegated-agent-cannot-delegate-again,a-scheduled-assistant-hands-work-off-and-reports-back,a-person-thread-reads-as-person-origin,a-persons-message-reads-as-theirs,queued-message-runs-after-the-task,steer-changes-the-running-task,notifications-are-never-shown-to-another-user,a-member-sets-their-assistant-and-sees-it-on-their-identity,a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick,a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,an-access-request-shows-the-requesters-display-name,a-catalog-agent-shows-its-owners-display-name tests=workspace` | [ ] | |
| 2 | AC-1.6 to 1.9 | S4, S5, S6, S7 | AC-R27 to R34, R38, R39 | vam | **Sonnet 5.5 high**: authorization. It decides who may reach whom (tagged-in-this-task, depth one, no App runs, recipient usable), forces a card the policy cannot skip on the PEP path, and writes across two people's data in one transaction; plus a guest change | 180 min | 1 | **yes** (`vam-runtime` tool list) | once before the push `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S3-S7>,<R-ac1>` | `CI: scenarios=the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread,a-denied-request-sends-nothing,the-assistant-cannot-ask-someone-who-was-not-tagged,a-tag-sent-to-a-busy-assistant-counts-in-that-task,a-colleague-with-no-assistant-cannot-be-asked,the-assistant-hands-work-to-another-agent-and-reports-back,a-delegated-agent-cannot-delegate-again,a-scheduled-assistant-hands-work-off-and-reports-back,a-person-thread-reads-as-person-origin,a-persons-message-reads-as-theirs,queued-message-runs-after-the-task,steer-changes-the-running-task,notifications-are-never-shown-to-another-user,a-member-sets-their-assistant-and-sees-it-on-their-identity,a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick,approval-suspends-and-resumes,always-allow-and-always-deny-are-remembered,released-agent-approvals-are-once-only tests=workspace lane=yes` | [ ] | |
| 3 | AC-1.10 to 1.13 | S3 | AC-R35, R36, R37 (reads), R41 | vam | Sonnet 5.5 medium (run start path, thread and notification reads, OpenAPI, SDK, docs; the fence reuses `neutralise`) | 150 min | 1 to build; merges after 2 | no | after merging W2 in, once before the push `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S-all>,<R-ac1>,<R-ac0>`, `cargo run -p vam-e2e -- check`, `npm run check:gen` in `sdk/typescript` | `CI: scenarios=a-member-finds-colleagues-by-name-to-tag,a-tag-that-is-not-a-colleague-is-refused,the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread,a-denied-request-sends-nothing,the-assistant-cannot-ask-someone-who-was-not-tagged,a-tag-sent-to-a-busy-assistant-counts-in-that-task,a-colleague-with-no-assistant-cannot-be-asked,the-assistant-hands-work-to-another-agent-and-reports-back,a-delegated-agent-cannot-delegate-again,a-scheduled-assistant-hands-work-off-and-reports-back,a-person-thread-reads-as-person-origin,a-persons-message-reads-as-theirs,queued-message-runs-after-the-task,steer-changes-the-running-task,notifications-are-never-shown-to-another-user,a-member-sets-their-assistant-and-sees-it-on-their-identity,a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick,a-scheduled-thread-reads-as-schedule-origin,a-continued-thread-keeps-its-origin,decision-anywhere-clears-the-notification` | [ ] | |

S-all = S1 to S7; R-ac1 and R-ac0 as above. **Parallel worktrees:** W1 may be built beside W0 (W0 is
YAML and `vam-e2e` only; W1 merges W0 in before its one push, so it can move the `expectFail` steps).
W2 and W3 are built at the same time in two worktrees once W1 merges: they share no source file (W2:
`ask_person.rs`, `security.rs`, `host_tools.rs`, `manager.rs`, `session_targets.rs`, `workflow.rs`,
`api/catalog_release.rs`, `receipt.rs`, `vam-runtime`, the jig; W3: `api/threads.rs`, `api/spaces.rs`,
`origin_json`, `api/run_start.rs`, `api/notifications.rs`, `notifications.rs` read side, OpenAPI, SDK,
docs), only different `Status:` lines in the spec. W3 merges after W2 (S3 needs both). Only W3
regenerates the SDK. W1 changes `proto/`, W2 `vam-spec` (jig), W3 `vam-spec/tests/`: each runs the
workspace tests whatever the line says. Cost: four PRs, each pushed once when ready, fixes batched,
at most one re-run for an infrastructure failure. W2 alone runs the lane (about 10 more minutes).
**Deploy note:** W2 changes the guest runtime (`vam-runtime`: the `ask_person` schema and the
`mentioned_people` input). Every node needs the new runtime image with the new vamd; with an older
image the tool is never offered (design §7), so nothing breaks, but AC1 does not work there.

#### Open questions (each with a default)

1. **Where the card is forced.** **Default:** `gate_ask_person` before Cedar's generic suspend, modelled
   on `gate_start_playbook`; refusals deny with no card; a duplicate passes with no card and the host
   tool answers the first request (the per-digest grant would otherwise skip the card silently); a
   one-time grant for this exact call is the only allow; a Cedar deny (an org or node policy that
   denies the tool) stays a deny, since a gate never allows what Cedar refused. If "whatever the
   policy says" is meant to override a deny as well: **owner decision needed**.
2. **`mentions` on messages (AC-R26).** Thread-log records come from the model exchange and cannot be
   tied to an inbox row. **Default:** read-time join in the `agent_authors` style (ids stay in
   `runs.mentions` / `run_inbox.mentions`; the read adds `mentions [person]`), plus a class A row
   saying so; same JSON as the spec. Alternative: write ids into the log record in the recorder
   (larger, touches `thread_recorder.rs`).
3. **`requests` columns.** **Default:** create every design §3 column now (AC2's `reply`, `reason`,
   `ended_at`, `reported_at` stay NULL), so AC2 needs no migration.
4. **Queued and merged messages.** **Default:** a queued row's mentions are copied to the run it
   starts without a second check (`ask_person` re-checks the recipient); steers merged into a queued
   run at a task's end carry the union of their mentions.
5. **`created_via` of the request thread.** **Default:** `run`, as delegation threads (no CHECK change).
6. **Unique strings in shared-node scenarios.** **Default:** per-run display-name words and expanded
   usernames (`{tag}`, `{alias.username}`) in S1 and S7 instead of the spec prose's `ra`/`ad`/`bo`;
   same behaviour proved.
7. **The 20-id cap.** **Default:** each wave's line holds S-all (or its slice), R-ac1 and the three
   nearest others; the rest of R-ac0 runs in W3's local check. A `CI: full` run instead costs a full
   suite.
8. **Name of the attached text on `GET /v1/notifications/{id}`.** The spec gives no field name.
   **Default:** reuse `agentText {label, text}` (the app already draws it), label as the fence's second
   line. If AC3b wants a distinct field: owner decision (contract shape).
9. **Steer host line vs. `steers_in_log`.** **Default:** append at delivery, keep `run_inbox.text` as
   typed, match against the delivered form.
10. **Unit-test paths.** Spec names `catalog_release::…`, `vam-cli::people::…`, `vam-cli::run::…` and
    omits `tests::`. **Default:** tests at the real module paths (`api::catalog_release::tests`,
    `cmd::people::tests`, `cmd::run::tests`); class A row in W3.
11. **Receipt docs.** AC-R41 lists only the notifications page. **Default:** also add the `requests`
    row to `security/run-receipt.md` (docs only; the page lists `delegations` today).
12. **Wave count.** **Default:** three build waves (W2 ‖ W3). Folding W3 into W2 saves one CI run but
    makes the high-effort session also carry the read side and docs, and drops the parallelism.

**Phase close:** S1 to S7 `active` and green in CI; spec `status: verified`; team checklist below
finalised from S1 to S7; release to `main` on the owner's word together with the new runtime image
(AC2 builds on the lane right away; AC3b waits for AC1 and AC2 JSON).

#### Team checklist (AC1, draft)

Setup: deploy vamd, the `vam` CLI **and the new runtime image** from `feat/ask-colleague`. On start vamd
adds `runs.mentions`, `run_inbox.mentions`, the `requests` table and `threads.origin_request_id`. Optional
env: `VAMD_MAX_MENTIONS_PER_MESSAGE`, `VAMD_MAX_REQUESTS_PER_TASK`, `VAMD_MAX_REQUESTS_PER_DAY`,
`VAMD_MAX_OPEN_REQUESTS_PER_PAIR`, `VAMD_PEOPLE_PER_MINUTE`. You need two members, A and B (B with a
display name and an assistant picked), and a released agent whose tools rules have
`builtin:ask_person: ask`, picked by A.

1. A: `vam people <first letters of B's name>`. **See:** B's name, username, assistant "yes"; never A.
2. A: `vam run --mention <B's user id> "Ask B whether she has the contract details"`. **See:** an approval card "To B (@b)" with the exact message and no "always" choice.
3. A: allow it. **See:** the assistant says the request is open and ends; A's thread shows a `vam.request` card "open"; `GET /v1/runs/<id>/receipt` lists `requests` with ids and a digest, no text.
4. B: `GET /v1/notifications`. **See:** `request.received` titled "Request from A"; `GET /v1/notifications/<id>` shows the text, labelled as A's assistant's words.
5. B: open the request thread on her assistant. **See:** origin `request` from A, the request, no run yet, none of A's ids.
6. B: write in that thread. **See:** her assistant answers knowing the request; a second message later in that thread starts a task without it.
7. A: repeat step 2 and deny. **See:** B gets nothing new.
8. A: in a new task without a tag, ask the assistant to ask B again. **See:** it says B must be tagged again; no card.
9. Try to release an agent with `builtin:ask_person: allow`. **See:** refused (400).

Report: "AC1 pass", or the step number with the CLI output, the curl answer or a screenshot.

<!-- Also for the tracker on merge: Phase list row AC1 → "breakdown below, awaiting approval";
Explicitly later: none new. Progress log: "AC1 breakdown drafted (7 scenarios, W0 + 3 build waves, W2 ‖ W3)". -->

### Phase AC3a — App names

**Goal:** everywhere the Squrell App shows a person (header, Profile, org users, access requests,
marketplace and Org Settings owner lines) it shows the display name, with the username as a small
second line where names could clash. A member sets their own name on Profile; an org admin names
users on create and in the inspector. The app reads names only from the JSON AC0 froze; no vamd
change.  
**Depends on:** AC0's JSON as frozen in `spec/features/ask-colleague/0-display-names.md`
(approved 2026-12-05, Q2 2026-12-07), not AC0's build. Squrell-App lane `feat/ask-colleague` cut
from `main` at 7b3b53c. Runs in parallel with AC0's build and with AC1.  
**Spec:** `spec/features/ask-colleague/3a-app-names.md` (approved 2026-12-07, coordinator for
Roshan, fast-track; AC-R100 to AC-R117; Decisions 1 to 6).  
**Plan:** not approved (breakdown below).  
**Exit:** the six scenarios in `e2e/display-names.spec.ts` green in the Desktop Web project with no
pending marker left and no unmocked call; the spec-named unit tests green (vitest in CI, the two
`cargo test` tests in `src-tauri` run locally and pasted); one pass on JSON captured from the VAM
lane's AC0 (W4); every AC-R1xx `Status: met`; `yarn test` and the four mocked specs in `E2E_SPECS` green.

**Repos and lane.** All code and tests are in Squrell-App. Wave PRs target Squrell-App
`feat/ask-colleague`; the orchestrator reviews and merges them. VAM changes only this tracker
section and the spec's `Status:` lines: the section (and the S6 wording fix, question 1) lands in
the orchestrator's plan-approval commit on the VAM lane, and **one** docs-only VAM PR into
`feat/ask-colleague` at phase close flips AC-R100 to R117 to `met` and the spec to `verified`, with
the tracker ticks and progress row. A VAM PR per wave would add four runs and reviews for one-line
flips.

#### Code map (verified on Squrell-App `origin/feat/ask-colleague` at 7b3b53c)

Every spec file:line holds (within two lines) except where marked **drift**.

- **Identity**: `MeInfo` `src/types/vam.ts:32-49` (no `displayName`); `normalizeMePayload`
  `:333-385` copies named fields only and already models "absent in a live answer means none, never
  the fallback" for `adminOfAgents` and `primaryAgent` (`:362-371`), the pattern for AC-R100. Login
  answer read `:643-646` (`loginData.userId`, `.username`; `displayName` goes on `userMe` here,
  then `/v1/me` replaces it). `persistCurrentUser` `:847-861` writes both stores and fires
  `ME_UPDATED_EVENT`; `App.tsx:213` listens and passes the user down, so the header follows a save
  without a reload.
- **Tauri**: `MeInfo` `src-tauri/src/vamd.rs:37-61`, `LoginSession` `:464-476` (both drop
  `displayName`); `authenticated_put_with_key` already exists (`:728`, added by PA4);
  `vamd::put_my_primary_agent` `:761` and command `lib.rs:869`, registered in `generate_handler!`
  at `lib.rs:2529`: the pattern for both new commands. `serve_once` test helper `vamd.rs:3269`,
  pattern tests `me_info_keeps_primary_agent` `:3317` and
  `put_my_primary_agent_sends_the_idempotency_key_and_path` `:3336`. `list_users` and `create_user`
  pass raw JSON strings through (`vamd.rs:2068-2078`), so `displayName` on the list and on create
  needs no Rust change.
- **PUT service pattern**: `putMyPrimaryAgent` `src/services/primaryAgent.ts:12-33` (`apiPut` with
  `headers: {"Idempotency-Key"}`, `command`, `tauriArgs: {body, idempotencyKey}`).
- **Header**: `DashboardHeader.tsx:75-85` (`displayName` = username; `displayEmail` invents
  `<username>@squrell.ai`), menu top `:310-321`. **Drift:** the Delete account dialog is
  `DashboardHeader.tsx:491` (`{displayEmail}`), not `ProfilePage.tsx:491` (ProfilePage has 293
  lines). Existing test `src/components/dashboard/Dashboard.test.tsx:106` asserts
  `"Alice Cooper@squrell.ai"`: AC-R103 removes that text, so W1 changes the assertion (the spec's
  must-stay-green list does not name this file).
- **Profile**: identity summary `ProfilePage.tsx:189-192`; Account details `:211-245` (Username row
  `:221-227`); `MyAssistantSection` (`components/profile/`) below it is the inline-edit model.
- **Org users**: `UserAccount` and `parseUserAccount` `src/services/userAdmin.ts:99-115` (drops
  `displayName`); `createUser` `:182-196` (body `{username, password, role}`); `describeUserAdminError`
  `:325-339` maps **every** 409 to "That username is already taken": AC-R109's
  `username_matches_display_name:` must be checked before it. Row title `UsersList.tsx:696`;
  inspector heading `UserInspector.tsx:285-286`; `filterUsers` `userAdminView.ts:70-89`;
  `sortUsersBy` `:108-` (the "User" column is sort field `"username"`); `userCapabilities.isOperator`
  `:221`; `CreateUserDialog.tsx:30-61` (`FieldErrors` has `username`, `password`).
  `services/orgSettings.ts:43-55` `normalizeUserDirectoryItem` already keeps `displayName` (used by
  the policy and Org Settings owner lookups, AC-R115/R116).
- **Access requests**: `AccessRequest` `src/types/agentAccess.ts:44-56`, `parseAccessRequest`
  `:129-144`; `AccessReviewQueue.tsx:134` (`who = row.username ?? row.userId`), "Requested by"
  `:148`, aria-labels `:207-228`. `e2e/agent-access.spec.ts` E5/E5b click by those aria-labels with
  rows that carry no `label`, so they keep working when `who` falls back to the username.
- **Marketplace agents**: list built from `GET /v1/agents` only (`fetchLiveAgents`,
  `services/agents.ts:564-`, record to `AgentItem` at `:700-712`, `ownerUserId` `:709`); the app
  never calls `GET /v1/agents/{urn}`, so `owner` and `origin` must be carried from the list record
  (AC-R117 forbids a new read). `MarketplaceAgentsList.tsx:166` copies `ownerUserId` into
  `publisher`; detail `MarketplaceAgentDetailView.tsx:489` (`spec.ownerUserId || agent.publisher`),
  "by" `:1775-1781`; drawer `MarketplaceAgentPreviewDrawer.tsx:127-130`. **Trap (AC-R114):** the
  "created" filter `MarketplaceAgentsList.tsx:321-325` falls back to `agent.publisher`, and
  `MarketplaceSkillsList.tsx:429` passes `skill.publisher`; once `publisher` is a label both must
  read the owner id instead.
- **Marketplace skills**: `MarketplaceSkillsList.tsx:149-155` (`publisher` from `ownerUserId`, else
  "Squrell Platform"/"Workspace Node"); detail "by" `MarketplaceSkillDetailView.tsx:790-795`.
  `origin` type `src/types/vam.ts:1231-1237` (`marketplaceId`, `listingSlug`) **and a second copy**
  `services/orgSettings.ts:414-419` (not in the spec); no `.tsx` reads either key, so the rename to
  VAM's `marketplace`, `listing`, `ref`, `commit`, `packageDigest` is type-only.
- **Policies and Org Settings**: `MarketplacePolicyDetailView.tsx:158-163` (`ownerUsername`),
  `:838`, `:937`, `:1010`; `MarketplacePoliciesList.tsx:155` calls `listUsers` for every viewer and
  swallows a member's 403 to `[]` (an existing call; nothing new). `SkillsTable.tsx:103-106`
  (`user?.username || ownerId`: a raw id today), `PoliciesTable.tsx:104`; `AgentSkillsStep.tsx:57-61`
  `ownerName` (URN tail of `ownerUserId`), used `:316`.
- **Ownership**: `isCreatedByCurrentUser` `src/types/vam.ts:2840-` (ids, usernames, namespaces; never
  a label).
- **Tests and CI**: `.github/workflows/pr-tests.yml`: on every PR, `yarn tsc --noEmit` (includes
  test files), `yarn test`, then Playwright Desktop Web over `E2E_SPECS` (`:26-29`: agent-access,
  apps, my-assistant); concurrency cancels an in-progress run on a new push; `retries: 2` on CI
  (`playwright.config.ts`). No `cargo test` in CI. Pending convention (agent access W0 bb96315,
  PA4 `e2e/my-assistant.spec.ts:23-29`): `const pending = () => test.fail(!strict, "not built yet")`
  under an env switch, 5 s `actionTimeout` and `expect` timeout so a missing UI fails by assertion,
  never by test timeout (a timeout is not an expected failure); `beforeEach` skips other projects;
  `afterEach` asserts no unmocked call on green runs. Mock model `e2e/fixtures/myAssistantMock.ts`
  (seeds `vam_token`/`vam_saved_user` `:200-201`, 404 + record for anything off the allowlist
  `:361`, `expectNoUnmockedCalls` `:370`).

#### Scenario delta

All new: Playwright titles in a new `e2e/display-names.spec.ts`, Desktop Web project, vamd mocked by
a new stateful `e2e/fixtures/displayNamesMock.ts`. Ids verbatim from the spec. Requirement ids and
plan numbers never appear in test or fixture files.

| # | Scenario | Proves | Given (mock) | Red for the right reason (W0, first failing step) |
|---|---|---|---|---|
| D1 | `the-header-and-profile-show-the-display-name` | AC-R103, R104 (R100, R102 through `/v1/me`) | `/v1/me` `username: ada@example.com`, `displayName: "Ada Lovelace"`; second part without `displayName` | the pill reads `ada@example.com`, not "Ada Lovelace" |
| D2 | `a-member-sets-and-clears-their-display-name` | AC-R105, R106 | no display name; PUT queue 200 `{user}` echoing the trimmed body, then 200 without `displayName` | Profile has no "Display name" row / Edit control |
| D3 | `a-refused-display-name-is-explained` | AC-R107 | PUT queue 400 `{message: "display_name_invalid: matches another user's username"}`, then 500 | same: no "Display name" row / Edit control |
| D4 | `an-org-admin-names-users` | AC-R108, R109, R110 | org admin; `GET /v1/users` `bob` ("Bob Stone"), `cara` (none), `operator`; `POST /v1/users` queue 200 `{user}` then 409 `username_matches_display_name: …`; admin PUT 200 `{user}` | `bob`'s row title reads `bob`, not "Bob Stone" |
| D5 | `an-access-request-shows-the-requesters-name` | AC-R111 | agent admin; `GET /v1/access-requests` one pending request `{userId, username: bob, label: "Bob Stone"}`, one without `label` | the row reads "Requested by bob" |
| D6 | `marketplace-owner-lines-show-names-not-ids` | AC-R112, R113, R114 | member `userId: usr_bob`; `GET /v1/agents`: one with `ownerUserId: usr_bob`, `owner {userId, label: "Bob Stone", username}`; one `ownerUserId: marketplace:squrell`, `origin.marketplace: squrell`, no `owner`; one with neither; a skill with `owner` | the agent detail reads "by usr_bob" |

AC-R117 is proven by every scenario: the mock answers 404 to any vamd path off its allowlist, and
`afterEach` fails a green test that made one. Wrong reasons (any of them fails W0's review): a
failure in arrange (seeding, `page.goto`), a test timeout, an unmocked-call failure, a locator that
matches the old UI by accident, or a pass without the strict switch off.

Unit-test proven, no scenario (spec Proves lines): AC-R100 (`src/types/vam.me.test.ts::keeps
displayName from /v1/me`, `::a live /v1/me without displayName clears the saved one`), AC-R101
(`src-tauri/src/vamd.rs::me_info_keeps_display_name`,
`::put_display_name_commands_send_the_idempotency_key_and_path`, local `cargo test`), AC-R102
(`src/types/person.test.ts::label falls back from label to displayName to username to userId`),
AC-R115 (`src/components/marketplace/MarketplacePoliciesList.test.tsx::policy owner shows the
display name and username`), AC-R116 (`src/components/org/OrgSettingsSkillsWorkspace.test.tsx::owner
column shows the display name`, `src/components/agents/AgentSkillsStep.test.tsx::shows the owner's
label`). Extra unit tests named in scenario-proven requirements: AC-R103
`DashboardHeader.test.tsx::shows the display name with the username under it`, AC-R108
`userAdminView.test.ts::search matches the display name and sort uses the shown name`, AC-R111
`agentAccess.test.ts::parseAccessRequest keeps label`, AC-R114
`MarketplaceAgentsList.access.test.tsx::the created filter matches the owner id, not the owner label`.

**Must stay green** (spec list; all exist): `e2e/my-assistant.spec.ts`, `e2e/agent-access.spec.ts`,
`src/pages/ProfilePage.test.tsx`, `src/components/dashboard/DashboardHeader.test.tsx`,
`src/components/org/OrgSettingsUsersWorkspace.test.tsx`,
`src/components/marketplace/AccessReviewQueue.test.tsx`, `src/services/userAdmin.test.ts`,
`src/types/vam.me.test.ts`; plus all of `yarn test` and `e2e/apps.spec.ts` (CI runs them anyway).
Call this set **R-3a**.

#### Items

- [ ] **AC-3a.0** (W0, scenarios; no requirement flips): `e2e/display-names.spec.ts` with D1 to D6,
  each starting with `pending()` = `test.fail(!strict, "not built yet")`, strict switch
  `DISPLAY_NAMES_STRICT=1`; 5 s `actionTimeout` and `expect` timeout; `beforeEach` skips projects other
  than Desktop Web; `afterEach` asserts `expectNoUnmockedCalls(mock)` is empty on green runs.
  `e2e/fixtures/displayNamesMock.ts` (`installDisplayNamesMock(page, opts)`), in the style of
  `myAssistantMock.ts`: seeds the signed-in storage; state for `me` (optional `displayName`, role,
  scopes), `GET /v1/users` (`UserAccount`, `displayName` left out when none), `GET /v1/access-requests`
  (flat `label`), `GET /v1/agents` records (`owner` Person with all three fields, left out for
  `marketplace:` owners; `origin` with VAM's keys), the skills read the Marketplace skills tab uses;
  answer queues for `PUT /v1/me/display-name`, `PUT /v1/users/{id}/display-name` and `POST /v1/users`;
  records calls, bodies and the `Idempotency-Key` header; every other path the six screens already
  call is answered from a minimal state (allowlist taken from one non-strict run on the lane); anything
  else 404 and recorded. JSON shapes copied from the AC0 spec (AC-R10 to R13), not invented. Add
  `e2e/display-names.spec.ts` to `E2E_SPECS` in `pr-tests.yml` (part of AC-R117). Unit tests are
  **not** written in W0: each is written test-first in the wave that turns it green (several need types
  or modules that do not exist yet, and `yarn tsc --noEmit` checks test files; question 3). Red for the
  right reason as in the table, checked with the strict switch on; without it the file passes.
- [ ] **AC-3a.1** (W1; AC-R100): `MeInfo.displayName?: string`; `normalizeMePayload` keeps a trimmed
  non-empty string, and a live answer without one (absent, blank, not a string) yields none even when
  the fallback had one; the login answer's `displayName` goes on `userMe` (`vam.ts:643-646`) and is kept
  until `/v1/me` answers. Tests (new, in the existing file): `src/types/vam.me.test.ts::keeps displayName
  from /v1/me`, `::a live /v1/me without displayName clears the saved one`.
- [ ] **AC-3a.2** (W1; AC-R101): Tauri `MeInfo.display_name` and `LoginSession.display_name`
  (`Option<String>`, camelCase, `skip_serializing_if = "Option::is_none"`); the TS side copies
  `LoginSession.displayName` onto the identity as the web login does. `vamd::put_my_display_name(host,
  key, body, idempotency_key)` → `PUT /v1/me/display-name` and `vamd::put_user_display_name(host, key,
  user_id, body, idempotency_key)` → `PUT /v1/users/{encoded id}/display-name`, both over
  `authenticated_put_with_key`; commands `put_my_display_name` and `put_user_display_name` beside
  `put_my_primary_agent` (`lib.rs:869`), registered at `lib.rs:2529`. Tests:
  `src-tauri/src/vamd.rs::me_info_keeps_display_name`,
  `::put_display_name_commands_send_the_idempotency_key_and_path` (`serve_once`; both paths and keys),
  `cargo test display_name` in `src-tauri`, output pasted in the PR.
- [ ] **AC-3a.3** (W1; AC-R102): new `src/types/person.ts` with `personLabel({label, displayName,
  username, userId})` (served `label`, else trimmed `displayName`, else `username`, else `userId`) and
  one small shared `PersonName` component (React text only, never `ChatMarkdown` or HTML; `truncate`
  with the full name in `title`; optional username second line). Test (new file):
  `src/types/person.test.ts::label falls back from label to displayName to username to userId`.
- [ ] **AC-3a.4** (W1; AC-R103): `DashboardHeader` pill and menu top show `personLabel(activeUser)`;
  the menu's second line is the real username (no `@squrell.ai` synthesis; the `userEmail` prop only
  when there is no user); the Delete account dialog (`DashboardHeader.tsx:491`) shows the username.
  `Dashboard.test.tsx:106` changes from the made-up address to the username (the spec requires it).
  Test: `DashboardHeader.test.tsx::shows the display name with the username under it`.
- [ ] **AC-3a.5** (W1; AC-R104, R105, R106, R107): Profile identity summary shows the name; Account
  details gains a "Display name" row (value or "Not set") with an Edit control, Username row unchanged.
  Service `putMyDisplayName(displayName, idempotencyKey)` beside `putMyPrimaryAgent` (web header;
  Tauri `put_my_display_name`), body `{displayName}` trimmed, a new key per save, empty clears; the
  field refuses more than 64 characters (question 4). 200: `persistCurrentUser` with
  `user.displayName` (absent = none). 400 whose message starts `display_name_invalid:` shows the text
  after the prefix under the field; anything else "Could not save your name. Try again."; shown and
  stored name unchanged on any error. Turns green D1, D2, D3.
- [ ] **AC-3a.6** (W2; AC-R108, R109, R110): `UserAccount.displayName?`, kept by `parseUserAccount`
  (trimmed, non-empty). Row title and inspector heading use `PersonName` with the username line when a
  display name is set; `filterUsers` also matches `displayName`; sort field `"username"` orders by
  `personLabel`. Create dialog: optional "Display name" field (same 64 limit), `createUser` sends
  `displayName` only when not blank; a 400 `display_name_invalid:` goes to a new `displayName` field
  error, a 409 `username_matches_display_name:` to the username field error (checked before
  `describeUserAdminError`'s blanket 409 text); dialog stays open, nothing added. Inspector "Edit name"
  for every non-`operator` user, deactivated included; service `setUserDisplayName(userId, name, key)`
  (web header; Tauri `put_user_display_name`); a new key per save; empty clears; the `{user}` answer
  replaces the row; 400 shown as in AC-R107. Test: `src/components/org/userAdminView.test.ts::search
  matches the display name and sort uses the shown name`. Turns green D4.
- [ ] **AC-3a.7** (W2; AC-R111): `AccessRequest.label?`, kept by `parseAccessRequest`;
  `AccessReviewQueue` `who = personLabel(row)`, "Requested by <who>" with the username beside it when it
  differs; Approve, Deny and Revoke aria-labels use `who`. Test: `src/types/agentAccess.test.ts::
  parseAccessRequest keeps label`. Turns green D5.
- [ ] **AC-3a.8** (W3; AC-R112, R114): `AgentItem` (and the app's `AgentRecord`) carry `owner?: Person`
  and `origin?: CatalogOrigin` from the `GET /v1/agents` record (`services/agents.ts:700-712`); one
  helper `ownerLine(owner, origin)` → `owner.label`, else `from <marketplace>` with `squrell` → "Squrell",
  else none; used by `MarketplaceAgentsList.tsx:166`, the detail view (`:489`, no more
  `spec.ownerUserId`) and the drawer. The "created" filter reads `ownerUserId` / `owner.userId` only
  (drop the `agent.publisher` fallback at `:324`). Test:
  `src/components/marketplace/MarketplaceAgentsList.access.test.tsx::the created filter matches the
  owner id, not the owner label`.
- [ ] **AC-3a.9** (W3; AC-R113, R114): skills `publisher` = `owner.label`, else `from <marketplace>`
  (same mapping), else "Squrell Platform"/"Workspace Node"; never `ownerUserId`. The mapped skill keeps
  a separate owner id for the "created" filter (`MarketplaceSkillsList.tsx:429` stops passing
  `publisher`). Rename the `origin` keys in `src/types/vam.ts:1231-1237` and
  `services/orgSettings.ts:414-419` to `marketplace`, `listing`, `ref`, `commit`, `packageDigest`.
  Proven by D6 (skill step).
- [ ] **AC-3a.10** (W3; AC-R115, R116): policy detail owner line and reassign list
  (`MarketplacePolicyDetailView.tsx:158-163`, `:838`, `:937`, `:1010`) show `<displayName> @<username>`,
  or `@<username>` alone, from the existing directory read. `SkillsTable.tsx:103-106`,
  `PoliciesTable.tsx:104` and `AgentSkillsStep.tsx:57-61`/`:316` use `personLabel` from `owner`, else
  (admin) the directory entry, else `@username`; a skill owner is never a raw id (question 5 for a skill
  with neither). Tests: `MarketplacePoliciesList.test.tsx::policy owner shows the display name and
  username`, `OrgSettingsSkillsWorkspace.test.tsx::owner column shows the display name`,
  `AgentSkillsStep.test.tsx::shows the owner's label`. With AC-3a.8 and 3a.9, turns green D6.
- [ ] **AC-3a.11** (W4, phase close; AC-R117 and the spec's "one pass against the lane's real vamd"):
  capture the JSON AC0's serializers produce on the VAM lane (`/v1/me`, both PUT answers, `GET /v1/users`,
  `GET /v1/access-requests`, `GET /v1/agents` with an `owner` and a `marketplace:` row, from AC0's S1,
  S3, S4, S6 runs or its unit tests) into `e2e/fixtures/ac0/`, and re-run D1, D4, D5, D6 with the mock
  serving those bodies (question 2). All six titles strict-green, no `pending()` left, `E2E_SPECS`
  holds the file: AC-R117 met.

Each wave PR removes the `pending()` line of what it turns green and never edits a scenario's `then`;
a needed change is a spec change.

#### Waves

Squrell-App has no CI-tier parser: the `CI:` line names what the wave turns green (`e2e=` titles,
`unit=` vitest tests, `cargo=` local Rust tests); the workflow always runs tsc, all of vitest and the
four mocked specs. Every PR is pushed once when ready, fixes batched into one push (a new push cancels
the running workflow), at most one re-run for an infrastructure failure.

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Local check (once before the push) | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | AC-3a.0 | none (D1 to D6 red, right reason) | none | Squrell-App | Sonnet 5.5 low (tests and a mock in an existing style) | ~150K tokens, 60 min | approval | `yarn tsc --noEmit`; `DISPLAY_NAMES_STRICT=1 npx playwright test --project='Desktop Web' e2e/display-names.spec.ts` (all six fail at the step in the table); then without the switch over the four `E2E_SPECS` files (all pass) | `CI: e2e=the-header-and-profile-show-the-display-name,a-member-sets-and-clears-their-display-name,a-refused-display-name-is-explained,an-org-admin-names-users,an-access-request-shows-the-requesters-name,marketplace-owner-lines-show-names-not-ids (all pending)` | [ ] | |
| 1 | AC-3a.1 to 3a.5 | D1, D2, D3 | AC-R100 to R107 | Squrell-App | Sonnet 5.5 medium (identity store read on every start, web and Tauri Rust with two new write commands, a write path with two refusal kinds) | ~300K tokens, 120 min | 0 | `yarn tsc --noEmit`; `yarn test`; `cd src-tauri && cargo test display_name`; `DISPLAY_NAMES_STRICT=1 npx playwright test --project='Desktop Web' e2e/display-names.spec.ts -g "display-name"` for D1 to D3; non-strict run of the four `E2E_SPECS` | `CI: e2e=the-header-and-profile-show-the-display-name,a-member-sets-and-clears-their-display-name,a-refused-display-name-is-explained unit=src/types/vam.me.test.ts::keeps displayName from /v1/me,src/types/vam.me.test.ts::a live /v1/me without displayName clears the saved one,src/types/person.test.ts::label falls back from label to displayName to username to userId,src/components/dashboard/DashboardHeader.test.tsx::shows the display name with the username under it cargo=vamd::tests::me_info_keeps_display_name,vamd::tests::put_display_name_commands_send_the_idempotency_key_and_path (local, pasted)` | [ ] | |
| 2 | AC-3a.6, 3a.7 | D4, D5 | AC-R108 to R111 | Squrell-App | Sonnet 5.5 low (web only; reuses W1's person rule, PUT pattern and Tauri command; one form field, one inline editor, a field-routed error) | ~200K tokens, 90 min | 1 | `yarn tsc --noEmit`; `yarn test`; strict run `-g "org-admin-names-users|access-request-shows"`; non-strict four `E2E_SPECS` | `CI: e2e=an-org-admin-names-users,an-access-request-shows-the-requesters-name unit=src/components/org/userAdminView.test.ts::search matches the display name and sort uses the shown name,src/types/agentAccess.test.ts::parseAccessRequest keeps label` | [ ] | |
| 3 | AC-3a.8, 3a.9, 3a.10 | D6 | AC-R112 to R116 | Squrell-App | Sonnet 5.5 medium (type plumbing through the agent list and two origin types, nine view files, and the ownership rule that must not start reading labels) | ~300K tokens, 120 min | 1 (parallel with 2) | `yarn tsc --noEmit`; `yarn test`; strict run `-g "marketplace-owner-lines"`; non-strict four `E2E_SPECS` | `CI: e2e=marketplace-owner-lines-show-names-not-ids unit=src/components/marketplace/MarketplaceAgentsList.access.test.tsx::the created filter matches the owner id, not the owner label,src/components/marketplace/MarketplacePoliciesList.test.tsx::policy owner shows the display name and username,src/components/org/OrgSettingsSkillsWorkspace.test.tsx::owner column shows the display name,src/components/agents/AgentSkillsStep.test.tsx::shows the owner's label` | [ ] | |
| 4 | AC-3a.11 | D1, D4, D5, D6 again on captured AC0 JSON; all six strict | AC-R117 | Squrell-App | Sonnet 5.5 low (fixture JSON and a mock switch) | ~100K tokens, 45 min | 2 and 3; **AC0 W2 merged on the VAM lane** (`label`, `owner`) | `DISPLAY_NAMES_STRICT=1 npx playwright test --project='Desktop Web' e2e/display-names.spec.ts` (all six pass); `yarn test` | `CI: e2e=(every title in e2e/display-names.spec.ts)` | [ ] | |

**Order and parallelism.** W0 → W1 → (W2 ∥ W3) → W4. W2 and W3 touch different files (org users and
access requests vs marketplace and Org Settings owners); both remove `pending()` lines in different
test bodies of the same spec file, which merge cleanly; the second to merge takes the lane once
(one extra CI run at most). Only W4 waits for AC0's build; W0 to W3 run on the frozen JSON with vamd
mocked and do not wait for AC0 or AC1. If AC0 W2 has merged by the time W3 starts, fold W4 into W3
and save one CI run and one session. Cost: four or five Squrell-App PRs, one CI run each, plus one
docs-only VAM PR at close.

#### Open questions (each with a default)

1. **D6's `then` contradicts AC-R112.** The scenario says the install reads "from squrell"; AC-R112 and
   Decision 4 map `squrell` to "Squrell". **Default:** the orchestrator fixes the scenario line to
   "from Squrell" as a class A row (the requirement and decision are explicit) in the plan-approval
   commit, before W0 writes the test. Same commit: the Delete-dialog ref in AC-R103 becomes
   `DashboardHeader.tsx:491` (class A).
2. **"One pass against the lane's real vamd".** **Default:** as PA4 question 4, capture JSON produced by
   AC0 on the VAM lane as fixtures and re-run the reads (W4); no live vamd in Squrell-App tests. The
   owner's team checklist below is the live pass.
3. **Unit tests in W0.** **Default:** written test-first in their build wave, not as `it.fails` in W0
   (`tsc --noEmit` checks test files, and `person.test.ts` imports a module that does not exist yet).
   Cheaper W0, same proof.
4. **The 64-character limit.** An HTML `maxLength` counts UTF-16 units and would cut valid names with
   emoji that the server (Unicode scalar values) accepts. **Default:** count code points
   (`[...s].length`) and refuse over 64 with a field message; no `maxLength` attribute. App-only detail
   within Decision 6.
5. **Owner decision needed (small): a skill owner with neither `owner` nor a directory entry**
   (a member's view of a `marketplace:` install in the wizard or Org Settings). AC-R116 forbids a raw id
   but does not say what to show. **Default:** "from <marketplace>" as AC-R113 does (else nothing),
   applied unless the owner objects.
6. **Pending marker.** **Default:** the repo's `test.fail(!strict, "not built yet")` with
   `DISPLAY_NAMES_STRICT=1`, not `test.fixme`, which skips the test and cannot show it is red for the
   right reason or go red when it passes early.
7. **Members and `GET /v1/users`.** `MarketplacePoliciesList` already calls it for every viewer and
   swallows the 403. **Default:** leave it (AC-R117 allows existing calls; gating it is out of scope).
8. **Release order.** On a vamd without AC0 the Profile and admin PUTs answer 404 (shown as the generic
   error) and names fall back to usernames. **Default:** the Squrell-App release PR opens only after
   VAM's ask-colleague release (or an AC0-bearing release) merges to `main`.

No route or contract change is proposed; no other owner decision is needed.

**Phase close:** D1 to D6 green in strict mode in CI with no `pending()` left; W4 pass on AC0 JSON;
the VAM close PR flips AC-R100 to R117 to `met` and the spec to `verified`; team checklist below
finalised; release on the owner's word.

#### Team checklist (AC3a, draft)

About 10 minutes. Setup: deploy vamd from VAM `feat/ask-colleague` (AC0 merged) and build the app from
Squrell-App `feat/ask-colleague`. You need an org admin, a member who can request an agent that needs
approval, that agent's admin, and a publisher.

1. Member: open the app. **See:** the header pill and menu show the username; the menu's second line is
   the username (no `@squrell.ai`).
2. Member: Profile, Display name, Edit, type `  Test Person  `, Save. **See:** "Test Person" in Profile
   and the header without a reload.
3. Member: set the display name to an org admin's username. **See:** the server's reason under the field;
   the old name stays.
4. Member: clear the field and save. **See:** Profile reads "Not set"; the header shows the username.
5. Org admin: Org Settings, Users. Create a user with display name "New Person". **See:** the row reads
   "New Person" with the username under it; searching "person" finds it.
6. Org admin: open another user, Edit name, "Renamed Person". **See:** the row updates. The `operator`
   user offers no Edit name.
7. Member names themselves again and requests access to the approval agent; its admin opens Review.
   **See:** "Requested by <name>" with the username beside it; the Approve button names them.
8. Publisher names themselves and releases an agent; member opens it in the Marketplace. **See:** "by
   <publisher name>"; a marketplace-installed agent reads "from Squrell"; no page shows a `usr_` or
   `marketplace:` id.

Report: "AC3a pass", or the step number with a screenshot.

## Explicitly later

- AC1, AC2, AC3a, AC3b, AC4 breakdowns (each after its spec is approved).
- `owner` on `PolicyRecord` (no owner field today; AC0 Q2).
- OpenAPI entry for `GET /v1/playbooks` and a `PlaybookRecord` schema (gap found in the AC0 breakdown).
- A member CLI for display names (AC0 Q10).

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-12-07 | AC0 | Tracker opened; AC0 breakdown drafted (6 scenarios, W0 + 2 build waves), awaiting approval |
| 2026-12-07 | AC0 | W0 #309, W1 #311 merged; W2 #313 open |
| 2026-12-07 | AC1, AC3a | Specs approved (coordinator for Roshan, fast-track); breakdowns drafted (AC1 W0-W3, AC3a W0-W4), awaiting approval |
| 2026-12-07 | AC0 | CLOSED: W2 #313 merged. 18/18 requirements met, 6 new scenarios active and green in CI, 5 regression green. Fix cycles: W1 1 (clippy), W2 1 (scenario read as admin, approved; OpenAPI ApiError bodies). Spec verified. |
| 2026-12-07 | AC2 | Spec approved (coordinator for Roshan, fast-track), AC-R43..R57 |
