# Full-blown apps: results of FA8

Made-up data only. What was not run is written as not run (FA-R433). The text for the release note is in
`.cursor/workstreams/full-apps.md`, "FA8: follow-ups and the release note".

## Speed

`speed.md` is the result as written by run 52964269159 at commit `b19ca354`, on one of GitHub's machines with microVMs
(size in the file). A person's own server may be faster or slower.

- To measure on your own server: `sudo env "PATH=$PATH" scripts/apps-speed.sh --kit /path/to/vam-node-<version>-<target>`
  (`docs/src/content/docs/orchestrator/apps-speed.md`). Not yet tried with a real kit, so FA-R423 is not met yet.
- To measure on GitHub: `gh workflow run rust.yml --ref <branch> -f lane_only=true -f skip_vm_tests=true -f apps_speed=true`.
- One miss: the slow end of the first click after sleep, 1226 ms against a goal of 1000 ms. The middle value meets its goal.
  It is under twice the goal, so no step of FA-R421 was taken; it is in the release note.
- The time until the browser shows the screen was not measured (FA-R420 stays pending).

## Real microVMs (GitHub runs 52951310081 and 52964269159)

| What | Result |
|---|---|
| The two scenarios for new company rules (FA9) | passed |
| `an-app-made-of-files-works-on-a-microvm`, grown | passed |
| Guest tests of the core's locks, as root on the runner (not inside the VM) | passed |
| Free run of the CRM task with a scripted model | passed |
| `a-killed-microvm-keeps-every-press-that-said-saved` | failed in both runs; no saved press was lost. Mended in `a717cda0`, not yet run on a microVM |

## The paid model test

Built, not run. The owner tests with real models himself. No Token Pass run either. FA-R428, FA-R429 and FA-R431 are not met.

## Run in a cloud session (no microVM)

- Static `vam-app` builds for x86_64 and aarch64.
- Squrell App unit tests: 3288 passed (one golden test was fixed after).
- Squrell App live specs against a node with process guests: counter 1 of 1; screens 10 passed, 1 skipped (the publish
  during the test).
- Squrell App browser tests: 17 that fail also fail on `main`. `connector-admin-client` and `fix-card` fail only because
  the lane is behind `main`. `spaces-threads-schedule.spec.ts` does not load on `main`.
- After the change to the confirm question, desktop Chromium, the specs of the question and of app pages: 103 of 104; the
  other passed 4 of 4 when run again.

## Not run

- The full VAM test suite (`vam-orchestrator` integration tests, clippy, all process scenarios). It runs once on the joined
  release branch, so FA-R426 is not met yet.
- WebKit, the desktop app, mobile.
