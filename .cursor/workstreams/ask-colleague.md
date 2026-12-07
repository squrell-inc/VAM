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
| 0 | AC-0.0 | none (S1 to S6 red, right reason) | none | vam | Sonnet 5.5 low | 60 min | approval | no | `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S-all>,<R-ac>` and `cargo run -p vam-e2e -- check` | `CI: scenarios=a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,a-display-name-that-breaks-the-rules-is-refused,an-org-admin-names-a-user-and-creates-one-with-a-name,an-access-request-shows-the-requesters-display-name,an-org-admin-names-users-from-the-cli,a-catalog-agent-shows-its-owners-display-name,new-user-gets-a-generated-id-it-cannot-choose,email-username-signs-in-in-any-letter-case,a-member-sets-their-assistant-and-sees-it-on-their-identity,an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member,an-agent-admin-names-other-admins-from-the-cli` | [ ] | |
| 1 | AC-0.1, 0.2, 0.3, 0.4 | S1, S2, S3 | AC-R1 to R11, R18 | vam | Sonnet 5.5 medium (schema column, proto and baseline, two new routes, crosses vam-spec, vam-orchestrator and vam-cli test literals; not high: scope and operator checks reuse the existing helpers and add no new boundary) | 120 min | 0 | no | `cargo run -p vam-spec --example generate_baseline`, then once before the push `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S1-S3>,<R-ac>` | `CI: scenarios=a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,a-display-name-that-breaks-the-rules-is-refused,an-org-admin-names-a-user-and-creates-one-with-a-name,new-user-gets-a-generated-id-it-cannot-choose,email-username-signs-in-in-any-letter-case,a-member-sets-their-assistant-and-sees-it-on-their-identity,an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member,an-agent-admin-names-other-admins-from-the-cli tests=workspace` | [ ] | |
| 2 | AC-0.5, 0.6, 0.7, 0.8 | S4, S5, S6 | AC-R12 to R17 | vam | Sonnet 5.5 medium (crosses vam-orchestrator, vam-cli, OpenAPI, SDK and docs; catalog read paths) | 120 min | 1 | no | once before the push `scripts/ci/local.sh --fast --base origin/feat/ask-colleague --scenarios <S-all>,<R-ac>`, `cargo run -p vam-e2e -- check`, `npm run check:gen` in `sdk/typescript` | `CI: scenarios=a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,a-display-name-that-breaks-the-rules-is-refused,an-org-admin-names-a-user-and-creates-one-with-a-name,an-access-request-shows-the-requesters-display-name,an-org-admin-names-users-from-the-cli,a-catalog-agent-shows-its-owners-display-name,new-user-gets-a-generated-id-it-cannot-choose,email-username-signs-in-in-any-letter-case,a-member-sets-their-assistant-and-sees-it-on-their-identity,an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member,an-agent-admin-names-other-admins-from-the-cli` | [ ] | |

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

#### Team checklist (AC0, draft)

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

## Explicitly later

- AC1, AC2, AC3a, AC3b, AC4 breakdowns (each after its spec is approved).
- `owner` on `PolicyRecord` (no owner field today; AC0 Q2).
- OpenAPI entry for `GET /v1/playbooks` and a `PlaybookRecord` schema (gap found in the AC0 breakdown).
- A member CLI for display names (AC0 Q10).

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-12-07 | AC0 | Tracker opened; AC0 breakdown drafted (6 scenarios, W0 + 2 build waves), awaiting approval |
