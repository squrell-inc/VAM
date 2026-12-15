# Finding: why triage never picks `unblock` (HH6, HH-R65)

Status: finding only, no code change. Lane `harness-hardening`, phase HH6. Read against VAM
`fix/harness-hardening` at `9885011` and Squrell App `main`.

## Where triage chooses a route

1. At run start the guest reads the host's tool list and filters it
   (`crates/vam-runtime/src/agent.rs:139-153`, `crate::outbox::allowed_for`,
   `crates/vam-runtime/src/outbox.rs:122-138`). `choose_route` stays only with `loop.triage` on;
   `propose_change` stays only with `human.proposeChange` on.
2. The open routes are fixed from that filtered list
   (`crates/vam-runtime/src/triage.rs:47-56`, `RouteState::from_offered`), using
   `vam_spec::triage::open_routes` (`crates/vam-spec/src/triage.rs:53-65`): `do` and `decline`
   always, `make` with `page_publish`, `ask` with `ask_user`/`ask_person`, `hand` with
   `delegate_run`, and `unblock` only with `propose_change`.
3. The model then picks one of the open routes; a closed route is refused with the open list
   (`not_open_error`).

## Why `unblock` is never chosen in real runs

- Both switches are off by default: `loop.triage` (`crates/vam-spec/src/harness.rs:287-290, 330`)
  and `human.proposeChange` (`harness.rs:385-398`).
- No profile turns either on: `base` is `Harness::default()` (`harness.rs:520-523`), and
  `open-strong`/`open-small` (`harness.rs:526-543`) set thinking, examples, repair budget, loop
  detection and todo recital only.
- Squrell App sends no run harness at all (no `harness` field in its run requests on `main`), and
  the agent spec has no harness field, so every App run uses `base`.
- So in a real run either `choose_route` is not offered (no triage at all), or, when a caller turns
  `loop.triage` on alone, `propose_change` is filtered out and `unblock` is not in the enum. The
  model cannot pick a route it is never shown.
- Shared Apps also list `propose_change` among the tools an App run never gets
  (`crates/vam-orchestrator/src/app_surface.rs:413`), so App runs cannot open `unblock` even with
  both switches.
- The only place `unblock` opens is the scenario
  `a-request-needing-a-missing-tool-proposes-the-change`, which sends both switches on its run
  (`loop.triage` and `human.proposeChange`). It proves the path works when both are on; nothing
  in production sends that pair.

## Fix options

| Option | What | Size |
|---|---|---|
| A. Pair the switches | When `loop.triage` is on, offer `propose_change` too (or turn on `human.proposeChange` in the profile that turns on triage, such as the coming `standard` profile in HH11). Needs approvals on, as the capability map already checks (`capability_map.rs:104`). | S |
| B. Let the App choose | Give the agent spec (or the App surface) a setting for triage and proposals, so a person can turn them on per agent. This is a new field on an existing record, so it is an owner decision. | M |

Recommended: A inside HH11, once the `standard` profile has benchmark rows that show triage helps.
