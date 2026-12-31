---
title: Speed of apps
status: shipped
proves:
  - a-crm-with-many-people-is-measured
description: How to measure how fast apps are on your own server, what is measured, and how to read the results.
---

Apps have speed goals, counted in VAM from the request to the answer. The time until a browser shows the screen is not
in them. The goals, on a node with real small machines, with the example CRM of 5,000 people and 20,000 notes, each step
40 times (middle value, and the slow end that 95 of 100 are faster than):

| Step | Middle | Slow end |
|---|---|---|
| Open the app while its machine is awake | 0.1 s | 0.2 s |
| Change the screen | 0.2 s | 0.4 s |
| A press with SQL, with JavaScript | 0.2 s | 0.4 s |
| First click after the machine slept | 0.5 s | 1 s |

## Measure on your server

Numbers from another machine may be better or worse than yours. To measure on a server that runs a node installed from a
kit, check out the VAM repository on it, install `node` and `jq`, and run:

```sh
cargo build -p vam-e2e
sudo env "PATH=$PATH" scripts/apps-speed.sh --kit /path/to/vam-node-<version>-<target>
```

It starts a throwaway node beside yours, with a scripted model and no key, so it costs nothing. It takes about 20
minutes. The results are written to `target/e2e/apps-speed-…/apps-speed.md` and `.json`: the values of each step, VAM's
own `durationMs`, where the time went (waiting in line, starting the machine, the core, drawing, VAM's own checking), and
without goals: four apps at once, a press while the machine wakes, a message and an upload with the app open, publishing
an app of 40 screens, a first message after the company's rules changed, and the memory the host holds for a machine
with an app open.

`VAM_SPEED_ROUNDS=3` makes a short trial run, which the results say is not a measurement.

## What the node writes

With `VAM_TIMING=1` the node writes one log line for each open and press of an app, with the time of each part in
microseconds. It holds numbers, the page id and the status, never a name or a value of the app.
