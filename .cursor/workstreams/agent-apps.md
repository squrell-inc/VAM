# Workstream: Agents that use apps

```yaml
status: active
slug: agent-apps
current_phase: UA3
spec: spec/features/agent-apps/
```

## Goal

An agent checks the app it built, and later presses the buttons of an app for its person. Design:
`design/agent-apps.md`. Lane `feat/agent-apps` in VAM, Squrell-App and vam-marketplace.

## Phases

### Phase UA3: Agents test apps on a copy

**Depends on:** UA1 (the shared `page.json` and value checks)
**Plan:** approved 2026-12-24 by the coordinator, under Roshan's delegation
**Exit:** UA-R41 to UA-R57 `met`, the five scenarios active and green. UA-R58 waits for the nodes.

**Scenario delta**

| Scenario | Change | Layer | Why |
|---|---|---|---|
| `an-agent-tests-an-app-it-has-just-written` | new | process | UA-R45, UA-R53 |
| `an-app-test-leaves-the-real-data-alone` | new | process | UA-R45, UA-R50, UA-R55 |
| `a-broken-button-shows-its-error-in-the-app-test` | new | process | UA-R49, UA-R51, UA-R53 |
| `an-agent-that-may-not-publish-is-not-offered-the-app-test` | new | process | UA-R41 |
| `an-agent-that-may-not-run-commands-is-not-offered-the-app-test` | new | process | UA-R41 |

**Items**

- [x] `UA-3.1` `vam_spec::app_output`: one reading of the logic's answer, for a real press and a test. (UA-R49)
- [x] `UA-3.2` `vam_spec::blocks::app` and `vam-doc app-page`: one check and drawing of an app page. (UA-R51)
- [x] `UA-3.3` who gets the tool: `advertise.rs`, `security.rs`, `app_surface.rs`. (UA-R41 to UA-R43)
- [x] `UA-3.4` `vam-runtime` `try_app/`: the copy, the presses, the answer; folder rules and a start hook for
  `app_handler.rs`. (UA-R44 to UA-R55, UA-R57)
- [x] `UA-3.5` the app guide, step 2. (UA-R56)
- [ ] `UA-3.6` vam-marketplace #41, held until every node runs this VAM. (UA-R58)

**Before release:** rebuild the machine image (`vam-runtime`, `vam-doc`), and try a test in a real microVM: it was
built and tested as host processes only.
