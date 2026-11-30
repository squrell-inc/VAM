# Workstream: Apps and Spaces: deployed agents, shared Spaces, integrator kit

```yaml
status: active          # active | paused | done
slug: apps-spaces
current_phase: 8 (Phases 0, 2, 3 and 4 closed 2026-11-29, Phases 5, 6 and 7 built 2026-11-30)
base_branch: feat/apps-spaces
design_docs:
  - design/vam-apps-spaces.md   # read "Amendment 2026-11-28" first; it supersedes the phase list
  - design/self-aware.md        # S2 builds the set_space_agent_version seam P4 calls; S4 with P2
```

## Goal

A developer can deploy an agent as an App (one agent, one pinned version,
one App per environment), give their backend an App key, and give each of
their users, channels or tickets a private Space by an opaque ref, without
VAM learning who those people are. Runs for an App go through the one
`start_run`, on the App's pin, under the owner's agent access and the App's
forbid-only limits and secret bindings; idle Spaces are reaped and quotas
refuse with typed reasons. Done when P0 to P7 are closed (TypeScript SDK,
example app, docs page and Squrell-App Apps screens shipped) and the pilot
(one internal app, one client) has started on it. Personal use shows no
change at any point.

## Out of scope

- End-user approvals in shared Apps (v1 routes approvals to the App owner).
- App keys held in a browser; the short-lived-token widget is later.
- An image field on an App (the image is pinned inside the agent version,
  lane 2 I2).
- Environment promotion (`vam promote`, DX-92): staging and prod are two
  Apps.
- SDKs other than TypeScript before the pilot.
- Long work (E10 Phase 5) and harness H2-H4: held until the pilot.
- Org accounts; Space-scoped secrets; usage rollup and spend ceilings
  (design § What we are not building).

## Locked decisions

Do not re-litigate without editing this list. Source: `design/vam-apps-spaces.md`
§ Decision summary as replaced by the 2026-11-28 amendment §3.2, and
`work-outside-chat` locked decision 10 (ids are the identity), which this
tracker does not contradict.

**Apps-Spaces decision summary** (the design's locked summary as restated by
amendment §3.2; C1-C3 approved 2026-11-28; parts marked *proposed change* are
the amendment's changes and wait for the owner)

1. **Concepts.** Account, App, Space, Thread, Credential.
2. **App (C1).** The deployed agent: one agent URN and one pinned version;
   kind `personal` or `shared`; kind only changes defaults.
3. **One App per environment (C2).** Staging and prod are two Apps with
   separate Spaces, keys, secrets and quotas. "Environment" means
   staging/prod only.
4. **Shared App runs always name a Space (C3).** No shared default Space.
5. **Space.** A place, not an identity: one Drive9 workspace stored under its
   `sp_…` id; owner, agent and `app_id` are row columns. *Proposed change:* a shared-App Space
   is found by id or get-or-created by an opaque caller ref whose SHA-256 is
   stored as an idempotency key in `space_create_keys`; no `ref` column; the
   ref is never stored, logged or returned.
6. **Personal Apps.** One per `(owner, agent)`, created on first run; its
   draft and released default Spaces are today's default Spaces. The primary
   agent stays `users.primary_agent_urn` (amendment 2026-11-01).
7. **App pin authoritative (AS-2.6)** for shared-App Spaces;
   `AgentWorkspaceMismatch` stays as a consistency check. P4 routes App Spaces
   to the App pin by calling lane 3's `set_space_agent_version` (S2), where
   the `spaces` row is the authority and `workspace.json` is "last version run
   here", rewritten at the next session start (proposed, with Q10).
8. **Credentials.** One type on `api_keys` (shipped). App keys: holder
   `http`, `target_kind = 'app'`; never issued before the bearer path narrows
   them to their App.
9. **Holder.** `http` or `broker:<id>`; refused on any other transport.
10. **Authority.** Owner ∩ App limit; the App limit is forbid-only; personal
    Apps have none. Space is never a Cedar principal.
11. **Secrets.** Personal App: all owner secrets. Shared App: listed vault
    keys only (none at all between P4 and P5, AS-4.5).
12. **Target resolution.** Request → Credential → default → error; a request
    may only narrow a Credential.
13. **Retention.** `keep` (personal default) or `idle_ttl` capped at 30 days;
    per-Space `keep`.
14. **Existing state.** Nothing is moved or renamed (`work-outside-chat`
    decision 10). *Proposed change:* P2 only fills NULL `spaces.app_id`; a
    NULL `app_id` reads as the personal App of `(owner_user_id, agent_urn)`.

**Owner approvals 2026-11-28** (15-18, 20; 19 follows from agent-access A7,
approved 2026-11-27)

15. **App owner** is the developer who creates it; org admins
    (`users:admin`) can reassign it. Reassignment moves the App's Spaces and
    their idempotency rows in one transaction (that mechanism is proposed).
16. **Approvals** in shared Apps go to the App owner (and org admins) in v1,
    or the App uses read-only playbooks.
17. **App keys are backend-only in v1.**
18. **Integrator kit in TypeScript first.**
19. **Agent access applies to Apps** (agent-access A7): every App run passes
    `start_run`, so the App owner's access is checked at each start; creating
    or reassigning an App needs access; a revoke stops the next run and does
    not kill a live one.
20. **Long work stays design-only until the first pilot; harness H2-H4 held
    until pilots give real tasks.**

**Proposals (owner has not answered; not locked)**

- **Q10** Shared-App Spaces follow the App's pin (one write moves all; live
  runs finish on the old version); personal Spaces stay pinned with an
  "Agent updated, use vX?" prompt. Seam `set_space_agent_version` shared
  with lane 3 S2/S4 (`design/self-aware.md`, `.cursor/workstreams/self-aware.md`).
- **Q11** Minimal yank: a yanked version refuses new runs; Spaces and Apps on
  it get a forced upgrade prompt (settles DX-94).
- **Q12** The machine idea is called "VAM image"; "environment" stays
  staging/prod (`design/vam-image.md`, `.cursor/workstreams/vam-image.md`).
- **Q16** Lanes run in parallel on separate branches; one lane holds a hot
  file (`run_start.rs`, `catalog_resolve.rs`, `manager.rs`, agent spec proto)
  at a time. Apps P4 holds `run_start.rs` and `catalog_resolve.rs`; VAM
  image I2 starts after P4 merges and agent access is in `main`; self-aware
  S3 waits for agent access in `main`; S4 runs inside or after P2.
- **Owner question (P2):** bearer-path narrowing ships with App key issuance.
  The bearer path (`keys.rs:704-760`) ignores `target_kind` and `expires_at`
  for `http` keys; today's `main` mints no such key, so nothing is exposed
  until AS-2.7 (design amendment §1, §9 question 7).
- The App carries the DX-17 environment profile once DX-17 is implemented
  (design amendment 2026-11-28 §6).

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

P1 (one Credential type) shipped in E5 (`work-outside-chat`). Phase scope
and scenario names: design amendment 2026-11-28 §7.

### Done phases

Done phase sections are deleted; git history keeps them.

| Phase | Name | Done |
|---|---|---|
| 1 | One Credential type (AS-1.1 to AS-1.4) | E5, `work-outside-chat` Phase 1 |

### Phase 0 — Model frozen

**Goal:** The amendment is merged, the Cedar `App` entity is proven, the
protos are additive and the scenario list for P2-P7 is recorded.  
**Depends on:** none (owner answers given 2026-11-28)  
**Plan:** approved 2026-11-28 (breakdown below; owner answered "approved" to Q1-Q10)  
**Exit:** amendment merged; `cargo test -p vam-security` proves a forbid-only
App policy denies a tool its owner may use; AS-0.4 policy audit written;
`cargo test -p vam-spec` passes with the additive protos.

- [x] Design amendment 2026-11-28 merged (PRs 153 and 157)
- [x] AS-0.1 Proto (PR 161): `App`, `Space.app_id`, `RunSpec.app_id`, `RunStatus.app_id`, `CallerContext.app_id = 11`
- [x] AS-0.3 Cedar `App` entity and forbid-only tests (PR 164; `evaluate_in_app`)
- [x] AS-0.4 Policy audit (`principal ==` vs `in`) (PR 164, design amendment 2026-11-28 audit section)
- [x] Scenario names for P2-P7 confirmed (list in the Phase 0 breakdown, Scenario delta)

**Frozen numbers (W1):** `Space.app_id = 8`, `RunSpec.app_id = 14`, `RunStatus.app_id = 24`, `CallerContext.app_id = 11`, `App` fields 1-8. Self-aware S2 starts new `Space` fields at 9.

#### Phase 0 breakdown (approved 2026-11-28)

Read-only breakdown, 2026-11-28, against `feat/apps-spaces` @ `f1c1431`. Format: `phase-playbook.md`
§3 step 2, as `agent-access/p3-breakdown.md`. Item prefix `AS-0.n`. `Decide: NOW (proof: tracker
exit; cost 1: two crates plus proto)`. `lane: no` for every wave: no guest or VM path changes
behaviour, although `proto/` matches the full-tier lane filter (`scripts/ci/plan.sh:38`) on the
release PR.

##### Scenario delta

**P0 turns no scenario green** (design §7 P0: "PDP and proto unit tests only"). So **no wave 0**:
there is nothing to write as `pending`. P0's scenario work is to record the names below in the
tracker. Existing scenarios that guard files P0 touches are re-run in W1:
`space-and-thread-can-be-renamed-in-place` (guards `api/spaces.rs`),
`broker-cannot-be-given-an-mcp-credential` (guards `caller_context.rs`) and
`trigger-starts-a-run-as-the-grant-owner` (CallerContext stamping).

**Names for P2 to P7** (design `:1050-1197`; all `process` unless marked). World pieces that exist:
`org-admin`, `org-administrator`, `org-publisher`, `org-member`, `org-member-email`, `agent-plain`,
`agent-with-guarded-tool`, `agent-with-shell-and-secret-skill`, `agent-with-egress-probe`. New
pieces (none exists, so no clash): `shared-app`, and the variants below.

| Phase | Scenario | Given (world pieces) | Flag |
|---|---|---|---|
| P2 | `a-developer-creates-a-shared-app-pinned-to-a-released-version` | `org-publisher`, `agent-plain` | — |
| P2 | `an-app-cannot-be-created-for-an-agent-the-owner-may-not-use` | `org-member`, `agent-plain` + access-policy step | needs agent-access runner steps (not in `main`; P2 already depends on it) |
| P2 | `an-app-key-cannot-reach-the-owners-other-agents-or-keys` | `shared-app` (new) | — |
| P2 | `a-revoked-app-key-starts-nothing` | `shared-app` | — |
| P2 | `an-org-admin-reassigns-an-app-and-the-new-owner-gets-its-runs` | `org-admin`, `shared-app` | — |
| P2 | `agent-workspaces-are-isolated` | existing | unchanged, must stay green (file exists) |
| P3 | `the-same-ref-returns-the-same-space` | `shared-app` | — |
| P3 | `two-refs-get-two-private-spaces` | `shared-app` | — |
| P3 | `an-app-key-cannot-open-another-apps-space` | two `shared-app` (aliases via `as:`) | — |
| P3 | `an-app-key-without-spaces-create-cannot-make-a-space` | `shared-app` | — |
| P4 | `an-app-key-run-lands-in-the-named-space-on-the-apps-pin` | `shared-app` | — |
| P4 | `a-shared-app-run-without-a-space-is-refused` | `shared-app` | — |
| P4 | `a-request-cannot-widen-an-app-key` | `shared-app` | — |
| P4 | `an-app-run-is-refused-after-the-owners-access-is-revoked` | `shared-app`, access-policy step | agent-access steps |
| P4 | `moving-the-app-pin-moves-every-space-and-a-live-run-finishes-on-the-old-version` | `shared-app`, two releases | pending Q10; 79 chars (allowed) |
| P4 | `an-app-approval-reaches-the-app-owner` | `shared-app`, `agent-with-guarded-tool` | — |
| P5 | `an-app-limit-cannot-add-authority` | `shared-app` | — |
| P5 | `an-owner-cannot-change-a-released-prod-limit` | `shared-app` | — |
| P5 | `an-app-limit-denies-a-tool-its-owner-may-use` | `shared-app-write-file` | owner control run |
| P5 | `an-app-limit-denies-an-egress-host-its-owner-may-reach` | `shared-app-egress-probe` | — |
| P5 | `a-shared-app-run-reads-no-owner-secrets` | `shared-app-owner-token`, `agent-with-owner-token-skill` | AS-4.5 |
| P5 | `a-shared-app-reads-only-its-own-vault-secrets` | same, App secret set by API | — |
| P6 | `a-space-read-shows-when-its-history-expires` | `shared-app` | AS-6.5 |
| P6 | `an-app-key-keeps-its-own-space` | `shared-app` | AS-6.5 |
| P6 | `an-app-reports-runs-tokens-and-cost-per-space` | `shared-app`, two Spaces | AS-6.6 |
| P6 | `an-idle-shared-space-is-reaped-within-its-ttl` | `shared-app` | uses `POST /v1/admin/reap` |
| P6 | `a-kept-space-is-never-reaped` | `shared-app` | — |
| P6 | `a-space-with-a-parked-run-is-not-reaped` | `shared-app-guarded`, `agent-with-guarded-tool` | — |
| P6 | `deleting-a-space-erases-it-at-once` | `shared-app` | — |
| P6 | `erasing-a-space-scrubs-what-its-runs-held` | `shared-app-guarded` | added after the review |
| P6 | `an-app-over-its-space-rate-is-refused-with-a-typed-reason` | `shared-app` | the run cap is a unit test; see hand-off 2 |
| P7 | `the-sdk-creates-a-space-runs-and-follows-events` | `shared-app` | — |
| P7 | `the-sdk-answers-an-approval-and-the-run-resumes` | `shared-app`, `agent-with-guarded-tool` | — |
| P7 | `the-example-app-gives-two-visitors-two-private-spaces` | `shared-app` | — |
| P7 | `the-sdk-reads-a-spaces-usage-and-expiry` | `shared-app-with-idle-ttl` | proposed (AS-7.5) |
| P7 | `an-owner-creates-an-app-and-issues-a-key-in-the-app` | Squrell-App | `needs: ui` (exists, `scenario.rs:81-85`) |
| P7 | `the-apps-screen-shows-each-apps-spaces-and-pin` | Squrell-App | `needs: ui` |

Notes for P2's wave 0: `TAGS` has no `apps` (`scenario.rs:7-24`), so either use
`workspace`/`members`/`permissions` or add `apps` (a one-line `vam-e2e` change). A piece cannot
take parameters (only `as:`), which is why the variants are separate pieces.

##### Items

**AS-0.1 Additive proto** (W1).
- `proto/vam/v1/orchestrator.proto`: after `ListSpacesResponse` (`:1204`), a section "Apps" with
  `message App { string app_id = 1; string name = 2; string kind = 3; string agent_urn = 4;
  string agent_version = 5; string owner_user_id = 6; google.protobuf.Timestamp created_at = 7;
  google.protobuf.Timestamp deactivated_at = 8; }`. `kind` holds `personal` or `shared`.
  `deactivated_at` is absent while the App is active. `Space`: `string app_id = 8; // app_…;
  empty until Apps fill it (a NULL row reads as the personal App)`.
- `proto/vam/v1/workflow.proto`: `RunSpec` `string app_id = 14; // host-resolved; ignored until
  Apps resolution, never trusted from a client` (after `:232`); `RunStatus` `string app_id = 24;`
  (after `:365`).
- `proto/vam/v1/hosted_services.proto`: `CallerContext` `string app_id = 11; // host-stamped;
  empty for a personal run` (after `:140`).
- Literals: `crates/vam-orchestrator/src/caller_context.rs:77-88` (`app_id: String::new()`, plus a
  unit test that a stamped context has an empty `app_id`); `crates/vam-orchestrator/src/api/spaces.rs:33-43`;
  `crates/vam-spec/examples/generate_baseline.rs:192` (do **not** run it).
- New `crates/vam-spec/tests/app_contract.rs`: the four `app_id` numbers and `App` 1 to 8 are
  locked (pattern from `encoding.rs:574-607`); `App` JSON round-trips through `json_to_proto` /
  `proto_to_json` with `"kind":"shared"`; `Space`/`RunStatus` with an empty `app_id` print no
  `appId`; `RunSpec` JSON with `appId` parses (documents the inert input).
- Accept: `cargo test -p vam-spec`, `cargo check --workspace`, the three guarded scenarios green.

**AS-0.3 Cedar App entity** (W2).
- `crates/vam-security/schema/vam.cedarschema`: `entity App;` and `entity Agent in [App];`
  (`User` unchanged).
- `crates/vam-security/src/engine.rs`: `pub fn evaluate_in_app(&self, req: &EvaluationRequest,
  app_id: &str) -> DecisionOutcome` on `CedarPolicyEngine` and `ArcSwapPolicyEngine`. It shares the
  body of `evaluate` through a private `evaluate_with(req, Option<&str>)`, and `request_entities`
  gains the principal entity (`Agent` uid with parent `App`) plus the `App` entity, built as JSON.
  Deny with a diagnostic when the principal type is not `Agent`, or `app_id` fails `app_` plus 26
  lowercase base32 characters (the `spaces::mint_id` alphabet, `spaces.rs:31-52`). `evaluate`'s
  behaviour is byte-identical, and an empty Tool list still uses `Entities::empty()` when no App
  is given. Docs comment: forbid-only App limits are written `forbid (principal in App::"<id>",
  …)`. Validating that a limit is forbid-only is P5 (AS-5.1).
- `crates/vam-security/tests/pdp_tests.rs`: the four tests in Outcomes, and a strict-validation
  test showing that `forbid (principal in App::"app_…", …)` compiles against the default schema.
  The wave checks whether Cedar 4.12 (`Cargo.lock`) needs the parent entity present, and keeps
  the `App` entity in the store either way.
- Accept: `cargo test -p vam-security`, `cargo test -p vam-orchestrator security::` (the sample
  policies still compile against the schema, `security.rs:4315-4325`), `cargo check --workspace`.

**AS-0.4 Policy audit** (W2). A new subsection "AS-0.4 Policy audit (2026-11-28)" at the end of
amendment 2026-11-28 in `design/vam-apps-spaces.md`, built from issue 7: the list with file:line,
the verdict "no meaning change", the App-limit shape rule (forbid-only, `principal in App::"<id>"`,
never `==`), and the three P5 notes (egress principal, legacy converter, `App::` in agent
policies). It also notes the P5 alternative of a fourth Tool attribute `app_rule` beside
`agent_rule/source_rule/org_rule` (`pdp.rs:96-104`). That is a breaking schema change for every
`ToolEntity::new`, so the hierarchy stays the plan.

**AS-0.5 Scenario names and tracker** (close, phase session, docs-only PR). Copy the table above into
the P2 to P7 sections of the tracker, and record the numbers and the stale-line fixes.

##### Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | lane |
|---|---|---|---|---|---|---|---|---|
| 0 | none: no scenario turns green in P0 | — | — | — | — | — | — | — |
| 1 | AS-0.1 | none (re-runs 3 guarded scenarios) | vam | Sonnet 5.5 medium (new proto and API schema across `vam-spec` and `vam-orchestrator`) | 60 min | approval | `CI: scenarios=space-and-thread-can-be-renamed-in-place,broker-cannot-be-given-an-mcp-credential,trigger-starts-a-run-as-the-grant-owner tests=workspace` | no |
| 2 | AS-0.3, AS-0.4 | none | vam | Sonnet 5.5 high (the Cedar policy boundary; plan goes to the owner) | 90 min | 1 | `CI: tests=workspace` (`vam-security` forces it anyway) | no |
| review | phase close, read-only, W2 diff | — | — | Opus 5.5 high (Q8) | 20 min | 2 | — | — |
| close | AS-0.5, ticks, progress row | — | vam | phase session (Sonnet medium) | 20 min | review | docs-only (runs `docs.yml`) | no |

W1 and W2 touch different crates, but they run one at a time (playbook §3). W1 goes first so the
numbers are in the branch before S1 or I1 reach their proto items. Each PR targets
`feat/apps-spaces`, is titled `AS-0 W<n>: <summary>`, and says "Do not merge". Commits follow
AGENTS.md:256: the maintainer's identity with `git commit -s`, and no `Co-Authored-By`, session
links or "Generated with" lines.

**Files per wave.**
- W1: `proto/vam/v1/{orchestrator,workflow,hosted_services}.proto`, `crates/vam-orchestrator/src/caller_context.rs`,
  `crates/vam-orchestrator/src/api/spaces.rs`, `crates/vam-spec/examples/generate_baseline.rs`,
  `crates/vam-spec/tests/app_contract.rs` (new).
- W2: `crates/vam-security/schema/vam.cedarschema`, `crates/vam-security/src/engine.rs`,
  `crates/vam-security/tests/pdp_tests.rs`, `design/vam-apps-spaces.md` (audit section).
- Close: `.cursor/workstreams/apps-spaces.md`, `.cursor/workstreams/README.md` row,
  `design/vam-apps-spaces.md` (stale lines).

##### Lane collisions (wave 1 siblings)

| Lane | Proto files and numbers it may take | Other shared files | P0's position |
|---|---|---|---|
| S1 typed denials (`/mnt/project-files/self-aware/s1-breakdown.md` SA-1.1 to 1.5) | `common.proto`: new `Denial`, `DenialReason`, `SuggestedFix`, `FixChange`, `FixWho` (new messages, so no numbers on existing ones); packed into the existing `ErrorStatus.details` (`common.proto:172-177`); `events.proto`: `denial` on `PolicyDecidedPayload` and `EgressDecidedPayload` (their next free numbers); **regenerates `baseline/vam_descriptor.bin`** | `security.rs`, `api/mod.rs`, `api/error.rs`, `docs/api/openapi.yaml`, `vam-runtime/src/agent.rs`, possibly `encoding.rs` lock tests | P0 touches none of these files, does not run `generate_baseline`, and puts its lock test in a new file. It edits one line of `generate_baseline.rs` (a literal), which S1 runs but is not planned to edit. No overlap. |
| I1 curated bases (`.cursor/workstreams/vam-image.md` Phase 1) | `orchestrator.proto` `NodeStatus` (next free 17, for `status.images[]`) and `NodeBase`/new image message (`:81-133`); maybe `skills.proto` `SkillManifest` (next free 14, lockfile) | `golden.rs`, `node_base.rs`, `skill_package_resolve.rs`, `scripts/base/`, `vam-runtime` exec, `vam-cli` node init | Same file `orchestrator.proto`, different messages about 1,000 lines apart, no shared numbers, no name clash (`App` vs image names). W1 lands first. I1 rebases on a clean text merge. |
| S2 (later, not wave 1) | new fields on `vam.v1.Space` (`design/self-aware.md:252`) | `run_start.rs`, `catalog_resolve.rs` | P0 takes `Space` 8; S2 starts at 9 (Q10). |
| Agent access (when released to `main`) | `orchestrator.proto` `GetMeResponse` (`:704-718`) and new access messages; regenerates the baseline | `openapi.yaml` | No shared message or number. P0 leaves the baseline alone, so merging `main` later has no binary conflict. |

##### Test commands

```bash
cargo test -p vam-spec                       # conformance (one-way vs baseline), examples_json, openapi_yaml, app_contract; builds generate_baseline
cargo test -p vam-spec --test conformance    # the only proto drift check
cargo test -p vam-spec --test examples_json  # the CI `checks` job step
cargo test -p vam-security                   # pdp_tests incl. the App forbid tests
cargo test -p vam-orchestrator caller_context api::spaces security::
cargo test -p vam-schedule                   # CallerContext consumer (uses ..Default)
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
scripts/e2e/run.sh --scenarios space-and-thread-can-be-renamed-in-place,broker-cannot-be-given-an-mcp-credential,trigger-starts-a-run-as-the-grant-owner   # W1
scripts/ci/local.sh --fast --base origin/feat/apps-spaces
```

There is no OpenAPI drift check beyond `openapi_yaml.rs`'s named paths, no `buf`/proto lint, and
no generated docs. `cargo run -p vam-e2e -- check` runs only on the close PR (via `docs.yml`).

##### Risks

- **Inert `appId` input (Q4).** A client can send it and get no error. Nothing reads it before P4,
  and P4 must treat it as a request, never as a fact. Write this into P4's AS-4.3 acceptance.
- **Cedar dangling parents.** If 4.12 refuses a parent that is not in the store, the `App` entity
  is added (planned anyway). Strict validation of `principal in App::` on an action whose
  principals are `[Agent, User]` is possible for `Agent`, so it is accepted. W2 proves both in
  tests.
- **An unused `evaluate_in_app` until P5.** No fail-open risk: nothing calls it, and `evaluate` is
  unchanged. The risk moves to P5, where the PEP must call it at every site: tool (`security.rs:952,
  :1529`), path limb (`:1009`), advertise (`advertise.rs:289-340`), and the egress set (issue 7).
  P5's deny matrix (AS-5.4) is the proof.
- **The schema now accepts `App::` in agent policies** (issue 7). It is inert until P5, and P5
  refuses it at publish (Q6).
- **Text merge in `orchestrator.proto` with I1 and agent access.** Different hunks. W1 is small
  and lands early.
- **Generated module churn.** Editing any `vam.v1` file regenerates the single module that also
  holds `agentic_spec.proto`'s types. They are unchanged, and nothing generated is committed. The
  baseline is not regenerated.
- **Tracker size.** The scenario tables add about 3K tokens to `apps-spaces.md`, still under the
  40K rule (AGENTS.md §2.1).

##### Tracker, progress log and design edits at close

- Tracker P0: tick all five boxes. Set `Plan: approved <date>` and mark P0 done. AS-0.1 line gets
  the numbers (`Space.app_id = 8`, `RunSpec.app_id = 14`, `RunStatus.app_id = 24`,
  `CallerContext.app_id = 11`, `App` 1 to 8). Paste the scenario table into P2 to P7.
  `current_phase: 2 (blocked: agent access not in main)`, and the README row to match. Then
  delete the P0 section per playbook §7, leaving a "Done phases" row.
- Progress log row: `2026-MM-DD | 0 | AS-0.1 proto (PR …), AS-0.3 Cedar App entity and AS-0.4
  audit (PR …), scenario names P2-P7 recorded. Scoreboard: 0 green (none planned), 0 red, <n> fix
  cycles, <wall time>`.
- Design `vam-apps-spaces.md`: the AS-0.4 section (W2). §7 P0 AS-0.1 gets the concrete numbers
  (`:1026-1030`). §1 "Not on main" (`:807-809`) drops "a Cedar `App` entity", since the schema
  has it and the PEP does not yet. Amendment 2026-10-29 §4 `:238-239` points at
  `encoding.rs:574-607` and `vam-spec/tests/app_contract.rs` instead of `triggered-runs.md`. The
  §7 P2 table's Given "restricted agent" becomes `agent-plain` plus an access-policy step. One
  line under §2 says the original AS-0.2 `identity_requirement` flags are deferred to P4 (Q5).
- Coordinator note (Q10), so the S1, S2 and I1 sessions see the reserved numbers.

##### What must not be touched

`crates/vam-orchestrator/src/api/run_start.rs`, `catalog_resolve.rs`, `manager.rs`,
`proto/vam/v1/agentic_spec.proto`, `proto/vam/v1/baseline/*`, `docs/api/openapi.yaml`,
`docs/src/content/docs/**`, `crates/vam-orchestrator/src/security.rs`, `api/mod.rs`,
`common.proto`, `events.proto`. If a wave finds it needs one of these, it stops and the phase
session asks the owner.

### Phase 2 — Apps

**Goal:** Personal and shared Apps with a pinned version, and App keys.  
**Depends on:** Phase 0; agent access released to `main`  
**Plan:** approved 2026-11-29 (breakdown below; Roshan accepted all 11 recommendations)  
**Exit:** `/v1/apps` create (access checked), list, get, deactivate,
reassign; personal App on first run with no visible change; App keys issued
and narrowed to their App by the bearer path; `agent-workspaces-are-isolated`
stays green.

- [x] AS-2.1 `apps` table and store
- [x] AS-2.2 Personal App on run start; fill `spaces.app_id`
- [x] AS-2.5 Shared App API, reassignment, `vam apps`
- [x] AS-2.7 App keys and bearer-path narrowing

#### Phase 2 breakdown (approved 2026-11-29)

Read-only breakdown, 2026-11-29, against `feat/apps-spaces` @ `2c5f3c8` and `main` @ `19eb9b0`.
Format: `phase-playbook.md` §3 step 2, as the P0 breakdown. Item prefix `AS-2.n`.
`Decide: NOW — proof 3 (lane goal and P2 exit cannot be true without Apps; App key narrowing is a
security floor), cost 2 (one phase, new API, table and proto messages)`. `lane: no` for every wave:
no guest or VM path changes behaviour, although `crates/vam-orchestrator/` and `proto/` match the
microVM lane filter (`scripts/ci/plan.sh:37-38`) on the release PR.

##### B. Scenario delta

All `process`, tag `apps` (plus `members` or `permissions` where noted). World pieces that exist:
`org-admin`, `org-member`, `org-publisher`, `agent-plain`, `agent-with-builtins`. New piece:
`shared-app` (kind `app`, `requires: [org-publisher, agent-plain]`, owner `org-publisher`, one key).

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `a-developer-creates-a-shared-app-pinned-to-a-released-version` | new | process | `org-publisher`, `agent-plain` | P2 exit: create, list, get, CLI; draft pin refused |
| `an-app-cannot-be-created-for-an-agent-the-owner-may-not-use` | new | process | `org-admin`, `org-member`, `agent-plain` + access-policy step | §6: Hidden 404, Visible 403, nothing written |
| `an-app-key-cannot-reach-the-owners-other-agents-or-keys` | new | process | `shared-app` | AS-2.7 narrowing |
| `a-revoked-app-key-starts-nothing` | new | process | `shared-app` | revoke path (and deactivate) |
| `an-org-admin-reassigns-an-app-and-the-new-owner-gets-its-runs` | new (P4 changes it, Q8) | process | `org-admin`, `org-member`, `shared-app` | D1 |
| `a-first-run-makes-a-personal-app-and-nothing-else-changes` | new (Q7) | process | `org-member`, `agent-plain` | personal use, no visible change |
| `agent-workspaces-are-isolated` | unchanged, must stay green | process | existing | personal runs see no change |

Guarded scenarios re-run by the waves that touch their files: `space-and-thread-can-be-renamed-in-place`,
`names-are-only-labels` (`spaces.rs`), `a-playbook-run-in-a-bound-space-is-admitted-as-the-spaces-agent`
(`api/spaces.rs`), `schedule-for-a-new-workspace-runs-there` (grant `create_space`),
`grant-token-is-refused-over-http`, `member-chats-with-a-released-agent`,
`promotion-widens-a-default-key-but-not-a-narrowed-one`, `catalog-and-key-scopes-never-make-an-agent-admin`
(`keys.rs`, `api/auth.rs`).

##### A. Base and code map

- **Sync first.** Branch `feat/apps-spaces-sync-main` from `feat/apps-spaces`, `git merge
  origin/main`, resolve `orchestrator.proto` by keeping the `App` block and the agent access block
  (no shared names or numbers), take `main`'s `baseline/vam_descriptor.bin`, check
  `git diff --name-only --diff-filter=U` is empty before committing. PR into `feat/apps-spaces`
  with `CI: full`. After it merges every wave branch (`feat/apps-spaces-p2-w<n>`) is cut from
  `feat/apps-spaces`, and every PR targets it.
- **Only in `main` before the sync** (P2 builds on these): `crates/vam-orchestrator/src/agent_access.rs`
  (`agent_access`, `require_usable`, `refusal`, `is_agent_or_org_admin`), `api/agent_access.rs`,
  `run_start.rs:240-277` (`require_agent_admission`), `catalog.rs` admission reads with the rule
  (`:942-990`, `:1038-1095`), `api/auth.rs:307-328` (`require_replay_key`), `workflow.rs:684`
  (access schema init), `crates/vam-cli/src/cmd/access.rs` and `admins.rs` (the CLI pattern for
  `vam apps`), `vam-e2e` `identity-request` with `remember` and the access-policy step, and 24
  access scenarios.
- **Identical on both branches:** `keys.rs`, `credentials.rs`, `spaces.rs`, `grants.rs`.
- **Only on `feat/apps-spaces`:** the P0 work (`App`, the four `app_id` fields, `app_contract.rs`,
  the Cedar `App` entity and `evaluate_in_app`).

##### C. Wave 0 "scenarios"

Sonnet 5.5 low, after the sync. Writes the six new scenarios `pending` and the runner pieces, and
proves each red for the right reason with `scripts/e2e/run.sh --scenarios <id>`:

| Scenario | Expected fail (`expectFail`) | Why it is the right reason |
|---|---|---|
| `a-developer-creates-…` | `when.0`, product | `POST /v1/apps` answers 404 (no route) instead of 201 |
| `an-app-cannot-be-created-…` | `when.1`, product | the restrict step passes; the member's `POST /v1/apps` 404 lacks "not found in catalog" |
| `an-app-key-cannot-reach-…` | `given`, product | the `shared-app` piece's `POST /v1/apps` is refused |
| `a-revoked-app-key-starts-nothing` | `given`, product | same |
| `an-org-admin-reassigns-…` | `given`, product | same |
| `a-first-run-makes-a-personal-app-…` | `then.0`, product | the chat passes; `GET /v1/apps` is 404 |

Runner changes (one crate, `vam-e2e`): `apps` in `TAGS`; `PieceKind::App` (body: `name`, `agent`
piece, optional `version`; creates the App as the first `requires` org identity with a fixed
`Idempotency-Key`, mints one key, keeps the secret and `{{app:<alias>}}` id in memory, revokes the
key at cleanup); a refused piece reports `given`, class product; `Credential::AppKey` on
`identity-request` (`as` names the `app` alias); fixtures in `tests/check_fixtures.rs`. No product
code. `cargo run -p vam-e2e -- check` passes; scenario ids carry no plan tokens.

##### D. Items

**AS-2.1 `apps` table and store** (W1). New `crates/vam-orchestrator/src/apps.rs`:
`initialize_schema` creates `apps` exactly as design §4.1 (`:868-883`, including the P5/P6 NULL
columns and `apps_personal` partial unique index) and `app_create_keys(owner_user_id,
idempotency_key, app_id, PRIMARY KEY(owner_user_id, idempotency_key))`; `AppRow`; ids
`spaces::mint_id("app_")` (P0's Cedar check expects `app_` plus 26 base32); `get_app(viewer, id,
org_admin)` (foreign is NotFound, like `get_space`), `list_apps(owner, kind, cursor, limit)`,
`create_shared_app_once`, `deactivate_app`. Registered in `workflow.rs` after `spaces::initialize_schema`
(`:674`) and in `lib.rs`. Accept: unit tests for the schema, the partial index (one personal App per
`(owner, agent)`, many shared), foreign get NotFound, idempotent create; `cargo test -p
vam-orchestrator apps::`.

**AS-2.2 Personal App on bind; fill `spaces.app_id`** (W1). In `spaces.rs`: `SpaceRow.app_id`,
`SPACE_COLUMNS`, `space_from_row`; a private `fill_personal_app_in(conn, owner, space_id, agent)`
that does `INSERT OR IGNORE` of the personal App (`name` = the agent URN, `agent_version` NULL),
selects it, and `UPDATE spaces SET app_id = ? WHERE space_id = ? AND app_id IS NULL`. Called under
the existing lock from `default_space` (agent known), `create_space` (agent known),
`create_space_once`, `bind_space_agent` (when it bound), and from `resolve_place` for a returned
row with an agent and NULL `app_id`. A failure to fill is logged at warn and never fails the run
(design `:889-892`). Startup pass `apps::fill_personal_apps(conn)` after schema init: only NULL
`app_id` with a non-empty `agent_urn`, safe to rerun. `api/spaces.rs` `space_message` maps
`row.app_id`. Accept: unit tests (default draft and released share one App; a grant Space and a
`POST /v1/spaces` Space get it; a NULL-agent default stays NULL; rerun of the pass changes nothing;
a shared `app_id` is never overwritten); the guarded `spaces.rs` scenarios and
`agent-workspaces-are-isolated` green.

**AS-2.5 Shared App API and `vam apps`** (W2; reassign in W3).
- Routes in new `api/apps.rs`, merged in `api/mod.rs` (one line next to `spaces::routes()`, `:214`):
  `POST /v1/apps {name, agentUrn, agentVersion?}` (`Idempotency-Key` required; `sessions:write`;
  issue 10's check before insert; `kind` is always `shared`, a `kind` field in the body is 400),
  `GET /v1/apps?kind=&pageToken=` (own Apps; `users:admin` may pass `ownerUserId=`),
  `GET /v1/apps/{id}` (owner or `users:admin`, else 404), `POST /v1/apps/{id}/deactivate` (owner or
  `users:admin`; personal is 400; idempotent; sets `deactivated_at`).
- Proto (new messages after `App`): `CreateAppRequest`, `ListAppsResponse {apps, pagination}`,
  `DeactivateAppResponse`. JSON via `json_response("vam.v1.App", …)` as `api/spaces.rs` does.
- `docs/api/openapi.yaml` paths and schemas; `crates/vam-spec/tests/openapi_yaml.rs` named paths;
  `app_contract.rs` round-trips `CreateAppRequest` and `ListAppsResponse`.
- CLI: new `crates/vam-cli/src/cmd/apps.rs` (`create`, `list`, `show`, `deactivate`; `access.rs` is
  the pattern), `cmd/mod.rs`, `main.rs`, `client.rs`; `tests/cli_tests.rs`.
- Docs: `docs/src/content/docs/orchestrator/api.md` (Apps section), `getting-started/cli.md`
  (`vam apps`); `e2e/docs-features.yaml` row proven by the W2 scenarios (the integrator page is P7,
  so the `dev` page flag stays as the register requires).
- Accept: new `crates/vam-orchestrator/tests/apps_api.rs` (create, Hidden 404, Visible 403 with no
  row written, draft 400, idempotent replay, foreign get 404, deactivate, personal deactivate 400,
  list paging); turns green `a-developer-creates-…`, `an-app-cannot-be-created-…`,
  `a-first-run-makes-a-personal-app-…`.

**AS-2.7 App keys and bearer-path narrowing** (W3; spec in section H).
- `keys.rs`: `create_app_key(owner, app_id, name, expires_at)` writes `holder 'http'`,
  `target_kind 'app'`, `target_id`, `issued_via 'app'`, scopes the three capabilities,
  `scope_mode 'explicit'`; `authenticate_api_key` adds the expiry check, the unknown-target refusal,
  the App row checks and the capability rule (Q5).
- `api/auth.rs`: the allowlist and matcher in `bearer_auth_middleware`; `AuthContext::app_key()`
  returns `Some(app_id)` for handlers.
- `api/apps.rs`: `POST /v1/apps/{id}/keys {name, expiresAt?}` (owner only, App active, shared only;
  returns `CreateApiKeyResponse` with the secret once, no replay row), `GET /v1/apps/{id}/keys`
  (owner; no secrets). Revocation is the existing `DELETE /v1/keys/{id}` (owner-scoped).
- CLI `vam apps keys issue|list`. OpenAPI and docs rows as W2.
- Accept: unit tests in `keys.rs` and `api/auth.rs` (section H list); `apps_api.rs` key tests;
  every guarded `keys.rs`/`auth.rs` scenario green; turns green `an-app-key-cannot-reach-…` and
  `a-revoked-app-key-starts-nothing`.

**AS-2.5 (reassign)** (W3). `PUT /v1/apps/{id}/owner {userId, revokeKeys?}`: `users:admin` only
(an `agent_admins` row is not enough, as agent access decided); shared only; target user active
(`users.rs`, `reject_deactivated_user`) and `Usable` for the App's agent (`agent_access` with the
target's admin flag; Hidden 404, Visible 403); one transaction moves `apps.owner_user_id`,
`spaces.owner_user_id` where `app_id` matches, `space_create_keys` rows of those Spaces, and the App
keys' `owner_user_id` (or revokes them). `vam apps reassign <id> --to <user>`. Sends no message to
anyone (section I). Accept: unit test that a failure mid-way leaves every row as it was; turns green
`an-org-admin-reassigns-…`.

##### E. Waves

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | lane |
|---|---|---|---|---|---|---|---|---|
| sync | merge `main` into `feat/apps-spaces` | — (agent access and P0 tests stay green) | vam | Sonnet 5.5 low (one known proto conflict) | 30 min | owner OK (Q1) | `CI: full` | no |
| 0 | scenarios, `app` piece, `app-key` credential, `apps` tag | — (6 red, right reason) | vam | Sonnet 5.5 low | 60 min | sync | `CI: scenarios=<the 6 new ids>,agent-workspaces-are-isolated` | no |
| 1 | AS-2.1, AS-2.2 | none new (re-runs guarded) | vam | Sonnet 5.5 medium (new schema and a store path every run takes) | 75 min | 0 | `CI: scenarios=agent-workspaces-are-isolated,space-and-thread-can-be-renamed-in-place,names-are-only-labels,a-playbook-run-in-a-bound-space-is-admitted-as-the-spaces-agent,schedule-for-a-new-workspace-runs-there,member-chats-with-a-released-agent` | no |
| 2 | AS-2.5 (create, list, get, deactivate, CLI) | `a-developer-creates-a-shared-app-pinned-to-a-released-version`, `an-app-cannot-be-created-for-an-agent-the-owner-may-not-use`, `a-first-run-makes-a-personal-app-and-nothing-else-changes` | vam | Sonnet 5.5 medium (new API and proto across `vam-orchestrator`, `vam-spec`, `vam-cli`) | 120 min | 1 | `CI: scenarios=<those 3>,agent-workspaces-are-isolated tests=workspace` | no |
| 3 | AS-2.7, AS-2.5 (reassign) | `an-app-key-cannot-reach-the-owners-other-agents-or-keys`, `a-revoked-app-key-starts-nothing`, `an-org-admin-reassigns-an-app-and-the-new-owner-gets-its-runs` | vam | Sonnet 5.5 high (the auth boundary: bearer path and route allowlist; plan goes to the owner) | 120 min | 2 | `CI: scenarios=<those 3>,grant-token-is-refused-over-http,promotion-widens-a-default-key-but-not-a-narrowed-one,catalog-and-key-scopes-never-make-an-agent-admin,member-chats-with-a-released-agent tests=workspace` | no |
| review | read-only: W3 diff, W1 fill | — | — | Opus 5.5 high (Q11) | 30 min | 3 | — | — |
| close | ticks, progress row, P3/P4 notes | — | vam | phase session (Sonnet medium) | 20 min | review | docs-only (`docs.yml`) | no |

One wave at a time. Each PR targets `feat/apps-spaces`, is titled `AS-2 W<n>: <summary>` (sync:
`AS-2 sync: merge main into feat/apps-spaces`) and says "Do not merge". Commits follow AGENTS.md
(maintainer identity, `git commit -s`, no agent trailers or session links). Each wave records
`df -h /home/user` before building and stops under 3 GB free (working agreement, cleanup ladder).

**Files per wave.**
- sync: `proto/vam/v1/orchestrator.proto` (conflict), plus whatever `main` brings.
- W0: `crates/vam-e2e/src/{scenario,world,identity,engine}.rs`, `crates/vam-e2e/tests/check_fixtures.rs`,
  `e2e/world/shared-app.yaml`, six `e2e/scenarios/*.yaml`.
- W1: `crates/vam-orchestrator/src/{apps.rs (new),spaces.rs,workflow.rs,lib.rs}`, `api/spaces.rs`.
- W2: `crates/vam-orchestrator/src/{apps.rs,api/apps.rs (new),api/mod.rs}`, `tests/apps_api.rs` (new),
  `proto/vam/v1/orchestrator.proto`, `crates/vam-spec/tests/{app_contract,openapi_yaml}.rs`,
  `docs/api/openapi.yaml`, `crates/vam-cli/src/{cmd/apps.rs (new),cmd/mod.rs,main.rs,client.rs}`,
  `crates/vam-cli/tests/cli_tests.rs`, `docs/src/content/docs/{orchestrator/api.md,getting-started/cli.md}`,
  `e2e/docs-features.yaml`.
- W3: `crates/vam-orchestrator/src/{keys.rs,api/auth.rs,api/apps.rs,apps.rs}`, `tests/apps_api.rs`,
  `proto/vam/v1/orchestrator.proto`, `docs/api/openapi.yaml`, `crates/vam-spec/tests/openapi_yaml.rs`,
  `crates/vam-cli/src/cmd/apps.rs`, docs pages as W2.
- Close: `.cursor/workstreams/apps-spaces.md`, `.cursor/workstreams/README.md` row,
  `design/vam-apps-spaces.md` (stale lines, section M).

##### F. Hot files and lane overlap

| File or area | Who else | P2's position |
|---|---|---|
| `api/run_start.rs`, `catalog_resolve.rs`, `manager.rs`, `agentic_spec.proto` | S2 now (hot-file lock); Apps P4 later; I2 after P4 | **Not touched in P2.** Lane 1 holds them at P4, not P2. |
| `spaces.rs`, `api/spaces.rs` | S2 (`agent_version` columns, GET Space fields) | W1 first; S2's edits after W1 merges (Q3). |
| `orchestrator.proto` | S2 adds `Space` fields from 9 (P0 note) | New messages after `App` only; different hunks. |
| `docs/api/openapi.yaml`, `api/mod.rs` | S2 (Space upgrade route) | New `/v1/apps` paths; one `merge` line. Text merges. |
| `keys.rs`, `api/auth.rs` | none live (agent access released; S1 done) | W3 owns them for its duration. |
| S4 (App follow) | lane 3, on `feat/apps-spaces` | After P4 (Q10); P2 leaves its columns to it. |
| Squrell-App | P7 AS-7.4 | No wave in P2 (Q10). |

##### G. P0 hand-offs

- Frozen numbers: `Space.app_id = 8`, `RunSpec.app_id = 14`, `RunStatus.app_id = 24`,
  `CallerContext.app_id = 11`, `App` 1-8. P2 fills `Space.app_id` and returns `App`; it does not
  touch `RunSpec`/`RunStatus`/`CallerContext` (`app_id` stays empty there until P4, and a client
  `appId` on `POST /v1/runs` stays inert, P0 Q4).
- Cedar `App` entity and `evaluate_in_app` exist (`vam-security/src/engine.rs`, nine tests in
  `pdp_tests.rs`). P2 does not call them; personal Apps have no limit (locked decision 10).
- P5 must reject any `App` reference outside a plain `forbid (principal in App::"…", …)` scope,
  including `unless`/`!` forms, at catalog publish and when composing a run's policy set, before it
  wires `evaluate_in_app`; `security.rs:643` holds `Arc<dyn PolicyDecisionPoint>`, so P5 adds a
  defaulted trait method or a downcast; App egress limits compile per run set (fixed principal
  `Agent::"egress"`). P2 changes nothing here; the close copies this list unchanged into P5.
- App ids are minted by `spaces::mint_id` with prefix `app_`, which is the shape
  `evaluate_in_app` accepts.

##### H. App key bearer-path narrowing (W3 spec)

Order in `authenticate_api_key`: hash lookup; non-`http` holder refused (as today); revoked 403
(as today); **`expires_at <= now` 403 "API key has expired" for any `http` key (new)**;
**`target_kind` set and not `app` 401 (new, fail closed)**; for `target_kind = 'app'`: the `apps`
row exists, `deactivated_at` is NULL, `kind = 'shared'`, `owner_user_id` equals the key's owner,
else 403; owner role and deactivation (as today); scopes: ordinary keys unchanged, App keys get the
capability rule (Q5).

Middleware (`bearer_auth_middleware`, after `:156`): if the key is an App key, split the raw path
on `/`; refuse any segment that is empty (other than the leading one), `.`/`..`, or contains `%`;
match `(method, segments)` against the table `[(GET, ["v1","apps",ID])]` where `ID` must equal the
key's `target_id` exactly; no match is 403 `PERMISSION_DENIED` "an App key reaches only its own
App", returned before the router. Query strings are ignored for matching. P3 adds
`/v1/apps/{ID}/spaces…`, P4 adds `POST /v1/runs` and the run's events and approvals.

Unit tests (W3 acceptance): ordinary `http` key unchanged on every route it had; App key 200 on its
App; 403 on `GET /v1/agents`, `GET`/`POST /v1/keys`, `DELETE /v1/keys/{its own id}`, `GET /v1/spaces`,
`POST /v1/runs`, `GET /v1/apps`, `GET /v1/apps/{other App of the same owner}`, `POST
/v1/apps/{ID}/keys`, `PUT /v1/apps/{ID}/owner`; path tricks (`/v1/apps/{ID}/`, `//v1/apps/{ID}`,
`/v1/apps/%61pp_…`, `/v1/apps/{ID}/..`, upper-case id) refused; expired, revoked,
deactivated-App, owner-mismatch and unknown-target keys refused; a key whose owner lost
`sessions:write` and `runs:write` keeps none of the capabilities; an App key on `/v1/me` gets 401
(the middleware's existing mapping, `api/auth.rs:166-172`).

##### I. Scope guardrails

- Everything stays inside VAM (vamd, the `vam` CLI, the e2e runner) and, from P7, Squrell-App.
  No external service, no email, Slack or other channel is added or called.
- "Pinging" a user means assigning to their primary agent (`users.primary_agent_urn`). P2 pings
  nobody: a reassigned App simply appears in the new owner's `GET /v1/apps`. A later notice, if
  wanted, goes to the new owner's primary agent.
- Personal use shows no change: no new step in any chat, run, grant or Space flow; personal Apps
  have no limit, no secret change and cannot be edited by API; existing scenarios and CLI output are
  unchanged (W1 to W3 re-run the guarded ones; the release PR runs the smoke set).
- App keys are backend-only (D3); the docs line says so. No browser token in P2.

##### J. Test commands

```bash
cargo test -p vam-orchestrator apps:: spaces:: keys:: api::auth
cargo test -p vam-orchestrator --test apps_api
cargo test -p vam-spec                         # conformance, examples_json, openapi_yaml, app_contract
cargo test -p vam-cli --test cli_tests
cargo test -p vam-e2e                          # check_fixtures
cargo run -p vam-e2e -- check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
scripts/e2e/run.sh --scenarios <the wave's CI ids>
scripts/ci/local.sh --fast --base origin/feat/apps-spaces
```

##### K. Risks

- **Every run path now writes to `apps`.** Mitigation: the fill runs under the lock the store
  already holds, only on NULL, and never fails a run; W1's guarded scenarios and the review cover it.
- **Path matching in the allowlist.** A lax match is a bypass. Mitigation: exact segments, no
  escapes, unit tests for tricks, Opus review.
- **Ordinary keys regress.** The expiry check applies to all `http` keys, and none carries
  `expires_at` today (issue 6); unit test that a key with NULL `expires_at` is unaffected.
- **S2 collision in `spaces.rs`.** Mitigation: W1 first and small (Q3); the release PR merges `main`
  once.
- **Reassign leaves an ex-owner with a working App key** (Q6). Mitigation: `revokeKeys`, the listed
  keys in the response, and App-only reach.
- **Sync merge size** (58 commits, 14k lines). Mitigation: one known conflict, `CI: full`, no code
  edits in that PR.

##### L. What must not be touched

`api/run_start.rs`, `catalog_resolve.rs`, `manager.rs`, `proto/vam/v1/agentic_spec.proto`,
`proto/vam/v1/baseline/*` (except taking `main`'s in the sync), `crates/vam-security/**`,
`security.rs`, `caller_context.rs`, `inbox.rs`, `gateway.rs`, `grants.rs`, `workflow.proto`,
`hosted_services.proto`. A wave that needs one stops and the phase session asks the owner.

##### M. Tracker and design edits at close

- Tracker P2: tick AS-2.1, AS-2.2, AS-2.5, AS-2.7; `current_phase: 3`; README row; progress row
  `2026-MM-DD | 2 | sync (PR …), W0 (PR …), W1 personal Apps (PR …), W2 App API (PR …), W3 App keys
  and reassign (PR …). Scoreboard: 6 new green + isolation green, 0 red, <n> fix cycles, <wall time>`.
- P3 section: the allowlist gains `/v1/apps/{id}/spaces` rows; App Spaces get `app_id` at create
  (the personal fill never overwrites it); reassign already moves their `space_create_keys` rows.
- P4 section: fill `app_id` for NULL-agent default Spaces from the workspace binding (issue 4);
  `an-org-admin-reassigns-…` is `changed` (Q8); `POST /v1/runs` joins the allowlist with AS-4.1;
  App key capabilities `runs:start`/`spaces:create` are checked there.
- Design `vam-apps-spaces.md`: §4.1 App key line says capabilities plus allowlist (Q5); §4.2 adds
  App keys to the reassign transaction (Q6); §7 P2 says AS-2.2 lives in `spaces.rs` and adds the
  seventh scenario; §1 "Not on main" drops "agent access" once released.

### Phase 3 — Shared Spaces by ref

**Goal:** Get-or-create a shared-App Space by an opaque caller ref.  
**Depends on:** Phase 2  
**Plan:** approved 2026-11-29 (owner: "go with your recommendations"). Waves W0 scenarios, W1 mint hardening, W2 App Space routes and surface guard, W3 CLI, docs, review, close. Branches `feat/apps-spaces-p3-wN` into `feat/apps-spaces`.  
**Decided:** minting an App key needs `sessions:write` and `runs:write` (the base scope of every capability it grants; `keys:admin` is operator-only) and a new optional `capabilities` list on the mint request only narrows; `revokeKeys` stays false, the CLI makes the admin choose when live keys exist; ref is 1 to 256 bytes of UTF-8, exact bytes; an App Space is the App's, not the owner's: personal routes answer 404 for a Space of a shared App, the owner reads through `/v1/apps/{id}/spaces` read-only, only the App key creates Spaces; owner-only erase is Phase 6; the run-time `last_active_at` touch and the `run_start.rs` guard are Phase 4; environments stay two Apps on one node.  
**Exit:** the same ref returns the same Space; another App's Space is
unreachable; only the ref's hash is stored.

Scenarios (P3, W0, pending): `the-same-ref-returns-the-same-space`, `two-refs-get-two-private-spaces`, `an-app-key-cannot-open-another-apps-space`, `an-app-key-without-spaces-create-cannot-make-a-space`, `a-narrow-key-cannot-mint-a-wider-app-key`, `an-owner-cannot-see-or-change-an-app-space-from-their-own-workspaces`, `an-owner-reads-an-app-space-through-the-app-routes-but-cannot-write`. The header-key collision (`app:` prefix) is a unit test because the runner prefixes its own idempotency keys.

- [x] AS-3.4 `POST /v1/apps/{id}/spaces {ref}`, list and get by App (built in W2, PR 191; P2 hand-off: add the `/v1/apps/{id}/spaces` rows to `app_key_allowlist()` in `api/auth.rs`, each with a handler-level ownership check; App Spaces get `app_id` at create, the personal fill never overwrites it; reassign already moves their `space_create_keys` rows; P2 review follow-up: minting an App key needs only `sessions:write` while `POST /v1/keys` needs `keys:admin`, so a narrowed `sessions:write` key can mint App keys that outlive it. Decide before adding allowlist rows)
- [x] AS-3.5 `last_active_at` for App Spaces (touched on a get-or-create hit and on thread create; the run-time touch is AS-4.4 in `run_start.rs`)
- [x] `POST /v1/spaces` refuses `app:` idempotency keys (in `create_space_once`, unit test)

### Phase 4 — One `start_run` resolution

**Hand-off from P3:** (1) `run_start.rs` resolves a Space with `get_space` directly, so a personal-surface `POST /v1/runs` naming an App Space is still reachable: P4 closes it (an owner key refused for an App Space; an App key allowed only for its own App's Spaces) and adds `POST /v1/runs` and the run's events and approvals to `app_key_allowlist()`. (2) Touch `last_active_at` on every run of an App Space (AS-4.4); `touch_space` has no caller today. (3) Reading messages and files of an App Space joins the App routes read-only here with runs. (4) The bearer path treats an empty `target_kind` as an ordinary key (the credential path treats it as targeted); neither widens, but P4 may align them. (5) The mint rule and `capabilities` narrowing exist (P3 W1): `runs:start` and `spaces:create` are checked by P4. (6) `gateway.rs:664` starts a granted run on `get_space` with no App check; P3 stops a grant naming an App Space at issue (`grants.rs`), P4 adds the check at run start. (7) A Space of an App held by a user other than the App's owner stays out of reassign and of every route; only tests make one. (8) I1a (images) should start when the P4 plan is approved, so I2 can follow P4.

**Hand-off from P5:** (1) Org secret rows stay visible to App runs, as to every run (plan Q2 differed). (2) The limit is read once at session spawn; a warm session keeps the old limit (its digest shows in the bundle digest). (3) The owner of a prod App can still write App secrets and `allowedDestinations`; decide if writes follow the stage. (4) An App id acts as a pseudo-user: `resolve_thread_ref`, grant space lookups and connector parks need a pass. (5) Host-side outbound paths (MCP HTTP, `host_tools_http`, `connector_client`, HSP `egress_domains`) do not consult the limit. (6) Shared-App runs cannot mint run grants or read notifications. (7) A limit forbidding an action the PEP never sends is inert. (8) The `app` catalog kind comes after image lane I2.

**Hand-off to P5 and later (from P4):** (1) AS-4.5 moved to P5: a shared-App run still resolves its owner's secrets at tool time (`manager.rs` and `host_tools.rs` read the session owner); P5's bindings must replace that, with a scenario that needs a user-scoped secret piece (none exists). (2) A user-scoped secret requirement is admitted against the owner's vault at run start for App runs too. (3) Messages and files of an App Space have no read route for the owner or the App key (personal routes answer 404); add them read-only with P6 retention if wanted. (4) The yank refusal (Q11) is not built: a yanked pin is refused only if the catalog's own admission refuses it. (5) `set_space_agent_version` is still unused by Apps; S4 calls it so the pin shows in the Space UI. (6) Personal runs are stamped with their Space's App only when the Space has an App row (older Spaces fill lazily). (7) The empty `target_kind` alignment (P3 hand-off 4) is not changed: neither path widens.

**Goal:** App, Space and thread resolved once in `start_run`, on the App's pin.  
**Depends on:** Phases 2 and 3; lane 3 S2 (`set_space_agent_version`); holds `run_start.rs` and `catalog_resolve.rs` (Q16)  
**Plan:** not drafted  
**Exit:** resolution table proven for HTTP and the gateway; a shared-App run
without a Space is refused; the App pin is authoritative; the old request
shape is unchanged; a shared-App run resolves no owner secrets until
Phase 5 lands.

- [x] AS-4.1 Resolution in `start_run` (`api/app_runs.rs` resolve and check_place: App key on `POST /v1/runs`, owner, grant and queued paths refuse an App Space; a queued App message keeps its key's App; personal runs are stamped with their Space's App; the reassign scenario now shows the App key's run belongs to the new owner) (P2 hand-off: fill `app_id` for NULL-agent default Spaces from the workspace binding; `POST /v1/runs` joins the allowlist here and the App key capabilities `runs:start` and `spaces:create` are checked here; scenario `an-org-admin-reassigns-an-app-and-the-new-owner-gets-its-runs` is `changed` to add "a run by the App key belongs to the new owner")
- [x] AS-2.6 App pin authoritative (App row read in `start_run`; `PUT /v1/apps/{id}/version` moves it; `WorkspaceAgentBind.repin` lets the App pin replace an older workspace pin; the `set_space_agent_version` call stays with S4)
- [x] AS-4.3 Narrow, never widen (W1: own App, own Space, own agent and pin, `runs:start`)
- [x] AS-4.4 Stamp `app_id`; filter runs by App and Space (`runs.app_id` and `runs.space_id`, `RunStatus.app_id`, `GET /v1/runs?appId=&spaceId=`, App key list forced to its App, `touch_space` at run start)
- [x] AS-4.5 Shared-App runs resolve zero owner secrets until Phase 5 (MOVED to P5: tool-time secret resolution keys on the session owner across `manager.rs` and `host_tools.rs`, so it lands with the App's secret bindings; no P4 scenario)

### Phase 5 — App limits and secret bindings

**Goal:** A shared App can only take authority away from its owner.  
**Depends on:** Phases 0 and 4  
**Plan:** built 2026-11-30 (hybrid C: immutable digest-pinned limit with history, App-owned vault scope)  
**Hand-off from P0 (Opus review, PR 164):** (1) the engine does not itself enforce forbid-only: with the schema change, catalog publish accepts `permit (principal in App::...)` and `forbid ... unless { principal in App::... }`, which `evaluate_in_app` would honour. P5 must reject any `App` reference outside a plain forbid scope (and `unless`/`!` forms) at publish and when composing a run's policy set, before wiring `evaluate_in_app`. (2) `security.rs:643` holds `Arc<dyn PolicyDecisionPoint>`, so the inherent method is unreachable there: P5 adds a defaulted trait method or a downcast. (3) Egress checks use the fixed principal `Agent::"egress"`; compile App egress limits per run set.  
**Exit:** a shared-App run is denied a tool, a secret and an egress host its
owner could use.

- [x] AS-5.1 App limit in the PEP
- [x] AS-5.2 Secret bindings
- [x] AS-5.3 Layer order
- [x] AS-5.4 Deny matrix

### Phase 6 — Quotas and retention

**Goal:** Idle Spaces are reaped, quotas refuse with typed reasons.  
**Depends on:** Phases 3 and 4  
**Plan:** built 2026-11-30 (defaults: shared Apps idle_ttl 30 days; 10 concurrent runs, 30 Space creates a minute)  
**Hand-off from P6:** (1) The concurrent-run cap is soft: count-then-insert in `start_run`, and runs resumed from an approval are not re-counted. (2) No process scenario holds a run in flight long enough to prove the run cap; it has a unit test only. (3) HSP `RATE_LIMITED` for quota refusals is not wired (HTTP 429 only). (4) Erase scrubs prompts, results, queued messages and notifications but not the run event log or `sessions` rows; the run rows stay for usage. (5) The reaper skips Spaces whose workspace lock is held; a lock that is never released blocks reaping forever. (6) No reactivation path exists for a deactivated App, so its 30-day grace only delays erasure. (7) Personal Spaces are not reaped or erasable through App routes.  
**Exit:** idle Spaces reaped within the 30-day cap; quotas refuse with typed
reasons; erasure immediate.

- [x] AS-6.1 Retention policy and `spaces.keep`
- [x] AS-6.2 Reaper (skips locked and parked)
- [x] AS-6.3 Erasure and deactivation
- [x] AS-6.4 Quotas

### Phase 7 — Integrator kit and Apps screens

**Goal:** An outside developer can build on an App from TypeScript and manage it in Squrell-App.  
**Depends on:** Phase 4 (Phases 5 and 6 for the docs' limits section)  
**Plan:** https://claude.ai/artifact/QekBFBTxzRnm2KJBXySdN1 (30 Nov 2026; SDK in `sdk/typescript/`, Squrell-App lane branch `feat/apps-spaces`)  
**As built:** `sdk/typescript` (`@squrell/app-sdk`, in the VAM repo; types generated from `openapi.yaml`, CI `sdk` job), `examples/app-sdk`, docs `integrations/apps`, and Squrell-App `/apps` (PR 33 into its lane branch `feat/apps-spaces`). Runner step `node-script` runs repo Node scripts with an App key. The Space list now carries `keep`, `expiresAt` and `reapBlocked`.  
**Hand-off from P7:** (1) The SDK is built and tested but not published to npm; a manual publish workflow is still to add, on Roshan's word. (2) The Squrell-App Apps writes (create App, issue and revoke key, move pin) go over HTTP; the desktop (Tauri) build has no dedicated write commands for them. (3) Retention and quota edits stay in the CLI; the screens only read them. (4) The two UI scenarios are Playwright specs against a stateful mock; no live spec against a real vamd. (5) Customer-facing Apps cannot answer approvals (D2); they wait for the owner.  
**Exit:** TS SDK published (create Space, start run, follow
`/v1/runs/{id}/events`, answer approvals); example app runs against a
process-mode vamd; docs page live; Squrell-App Apps screens shipped.

- [x] AS-7.1 TypeScript SDK
- [x] AS-7.2 Example app
- [x] AS-7.3 Docs page
- [x] AS-7.4 Squrell-App Apps screens

## Explicitly later

Work that must not be pulled into this tracker.

- Pilot (one internal app, one client): follows Phase 7.
- End-user approvals; browser widget with short-lived tokens.
- Other-language SDKs.
- Self-aware lane items (lane 3, `.cursor/workstreams/self-aware.md`: typed
  denials, Space upgrade banner, bulk upgrade); P4 only calls the shared
  `set_space_agent_version` seam that S2 builds.
- VAM image lane items (lane 2, `.cursor/workstreams/vam-image.md`).
- Long work (`.cursor/workstreams/agent-runtime.md` Phase 5,
  `design/long-work.md`): waits for the pilot.

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-11-28 | — | Tracker opened; design amendment 2026-11-28 written (C1-C3 and owner decisions approved). Scoreboard: none yet |
| 2026-11-28 | 0 | Phase 0 built: W1 additive proto (PR 161), W2 Cedar App entity and audit (PR 164, Opus review GO, nothing blocking), merged into `feat/apps-spaces` 2026-11-29 at the owner's ask (head ab35415). Frozen numbers: Space 8, RunSpec 14, RunStatus 24, CallerContext 11, App 1-8. Scoreboard: 0 scenarios turned green (none planned), 3 guarded scenarios green, 0 red, 0 fix cycles, about 3 h wall time |
| 2026-11-29 | 2 | Phase 2 built: sync PR 173, W0 scenarios and runner (PR 175), W1 apps table and personal Apps (PR 176), W2 shared App API and `vam apps` (PR 178), W3 App keys, route narrowing and reassign (PR 181), all merged into `feat/apps-spaces` on the owner's ask. Opus security review of W3 and the W1 fill: GO, no High or Medium; Low follow-ups: mint scope (`sessions:write` vs `keys:admin`, decide in P3), `revokeKeys` defaults to false (docs say reassign first), `UPDATE spaces ... WHERE app_id` lacks `AND owner_user_id = old` (defence in depth), `credentials.rs:169` treats `Some("")` target as set. Scoreboard: 7 scenarios green (6 new plus the personal-App proof), `agent-workspaces-are-isolated` green, 0 red, 1 smoke flake re-run once, about 7 h wall time |
| 2026-11-29 | 3 | Phase 3 built: W0 scenarios (PR 186), W1 mint rule, `capabilities` narrowing, reassign guard, CLI `--keep-keys`/`--revoke-keys` (PR 187), W2 App Spaces by ref, App routes, surface guard and allowlist rows (PR 191), W3 CLI `vam apps spaces`, docs, close. Decided: an App Space is the App's, not the owner's workspace; owner reads only; environments stay two Apps on one node. Scoreboard: 7 scenarios green (1 in W1, 6 in W2), guarded set green, 0 red, 1 fix cycle (route-sweep test), disk cleaned twice |
| 2026-11-29 | 4 | Phase 4 built: W0 scenarios (PR 196), W1 resolution step and App key `POST /v1/runs` (PR 197), W2 pin-move route, run stamping and filters, App key run reads, workspace re-pin, chat-as-App-key runner step (PR 199), W3 CLI `vam apps pin` and `vam apps runs list`, docs, Opus review (GO with fixes, all applied: an App key never picks a run id, its idempotency key sees only its own App's runs, repin only for shared-App Spaces, queued App messages take the current pin, no playbookRef for App runs, no owner steering of an App run, 404 before agent access for an App Space), close. AS-4.5 (owner secrets) moved to P5. Scoreboard: 6 scenarios green (5 new, 1 changed), 0 red, wall about 3 h |
| 2026-11-30 | 5 | Phase 5 built: W0 scenarios (PR 205), W1 limit store, validation and routes (PR 206), W2 PEP enforcement for tools, paths and egress (PR 207), W3 App vault secrets, secret principal and Opus review fixes (PR 208). Hybrid C: limit is forbid-only, digest-pinned, with history; the owner changes it only in staging, an admin on prod. Closes AS-4.5. Scoreboard: 6 scenarios green, 0 red |
| 2026-11-30 | 6 | Phase 6 built: W0 scenarios (PR 211), W1 retention, `spaces.keep`, `expiresAt` and Space erase (PR 213), W2 reaper on the 60 s sweeper with the deactivated-App cascade and `POST /v1/admin/reap` (PR 214), W3 per-App quotas with typed 429, usage read, Opus review fixes (PR 215): erase now scrubs run content and refuses a held workspace lock, a queued message at the run cap stays queued, usage keeps erased Spaces, a Space erased mid-start cannot gain a run. Scoreboard: 9 scenarios green, 0 red |
