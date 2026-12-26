## What

<!-- One change. What it does and why. Link the issue, design doc or tracker phase. -->

<!-- CI runs only on PRs into main. For a PR into a lane or working branch, run the checks yourself and list below what passed and what was not run. -->

## How it is proved

<!-- Scenarios turned green or added (e2e/scenarios/), tests added, docs checks. -->

- [ ] Into a lane or working branch: `scripts/ci/local.sh --fast --base origin/<branch>` passes, plus this PR's scenarios (`--scenarios a,b`)
- [ ] Into `main`: CI is green
- Not run:
- [ ] Docs changed: `cargo run -p vam-e2e -- check` passes

## Checklist

- [ ] Every commit is signed off (`git commit -s`, see CONTRIBUTING.md)
- [ ] No secrets, `.env` files or real credentials
- [ ] Behaviour changes start from a scenario; no scenario's `then` was edited to pass
- [ ] Written by a coding agent? Say so here: <!-- yes / no -->
