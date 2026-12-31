# Speed of apps

Commit b19ca354a43144533df6613d137b85379358b97c, VAM 0.1.0-rc.11+dev, guests: vm. Measured 2026-12-31T13:24:30.456Z.
Machine: 4 cores (AMD EPYC 7763 64-Core Processor), 15.6 GiB, x64, kernel 7.0.0-1024-azure. Another machine may be faster or slower.
The CRM holds 5000 people and 20000 notes. Times are milliseconds from the request to the last byte, as a caller on the same machine counts them.

| Step | n | Middle | Slow end | Goal middle | Goal slow end | Met | VAM's durationMs |
|---|---|---|---|---|---|---|---|
| Open the app while its machine is awake | 40 | 26 | 27.9 | 100 | 200 | yes | 12 |
| Change the screen | 40 | 23 | 25.7 | 200 | 400 | yes | 11 |
| A press with SQL (add_note) | 40 | 86.1 | 105 | 200 | 400 | yes | 72.5 |
| A press with JavaScript (add_person) | 40 | 86.3 | 100.8 | 200 | 400 | yes | 73 |
| First click after the machine slept (open at a screen) | 40 | 262.9 | 1226.2 | 500 | 1000 | no | 248 |

Where the time went (middle of each part; checking is all of VAM's own work that is none of the others):

| Step | Line | Machine | Core | Drawing | Checking |
|---|---|---|---|---|---|
| Open the app while its machine is awake | 0 | 0.1 | 10.3 | 9.5 | 2.7 |
| Change the screen | 0 | 0 | 8.5 | 8.5 | 2.6 |
| A press with SQL (add_note) | 0 | 0.1 | 70 | 8.6 | 3.5 |
| A press with JavaScript (add_person) | 0 | 0 | 70.9 | 8.4 | 3.6 |
| First click after the machine slept (open at a screen) | 0 | 179.1 | 62.1 | 8.6 | 3.7 |

Without goals:

| Step | n | Middle | Slow end |
|---|---|---|---|
| Open, four apps at once | 20 | 37.3 | 44 |
| Press with JavaScript, four apps at once | 20 | 108.7 | 126.1 |
| A press while the machine wakes | 5 | 296.8 | 2502.1 |
| A message to the agent while the app is open (scripted model) | 5 | 7327.8 | 7436.5 |
| An upload of 1 MiB while the app is open | 5 | 3559.2 | 3563.5 |
| Publishing an app of 40 screens (from the message to the run's end) | 5 | 3983.6 | 3989.1 |
| A first message in a new Space, rules unchanged (scripted model) | 5 | 3781.2 | 3792.8 |
| A first message in a new Space, right after the rules changed | 5 | 3777.4 | 3779.7 |

Memory the host holds for the machine of an open app (MiB, Rss / Pss): 39.9 / 39.8, 39.7 / 39.7, 39.7 / 39.7, 39.6 / 39.6, 39.9 / 39.8.

Everything ran.
