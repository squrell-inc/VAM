# Better agents: repairs and a test we can trust

**Approved by Roshan, 29 December 2026, 11:38 PM IST, with the recommended answers.** Spec code: BA. Phases BA1 to BA3. Lane: `feat/better-agents`. Nothing is built yet.

Design 1 of 2, for parts A, C and D of the [approved scope](https://claude.ai/artifact/73ZzREtZuadGf3FXqt53cV). Part B, the hold after a skipped question, has its [own page](better-agents-hold.md). 29 December 2026, read against VAM main `b13bb8b1`.

## 1. What it solves

Agents lose calls to our own mistakes, and our score mixes agent mistakes with test mistakes. We repair both, so that each later change can be judged fairly.

## 2. How it works

**One scoring run**

```mermaid
sequenceDiagram
  participant T as This lane
  participant G as GitHub machine
  participant V as VAM machine
  participant M as DeepSeek or GLM
  T->>G: Start the benchmark by hand
  G->>V: A clean VAM machine for each try
  V->>M: Model calls, Token Pass only
  M-->>V: Answers
  V-->>G: Files, cards and calls made
  G->>G: Pass, agent's mistake, or our own fault
  G-->>T: Scores and the record of each try
```

**One improvement round**

```mermaid
flowchart TD
  A["Pick the biggest fault left"] --> B["Change one thing"]
  B --> C["Score old and new on the 26 tuning jobs, 5 tries each"]
  C --> D{"Clearly better, and nothing got worse?"}
  D -->|"yes"| K["Keep it"]
  D -->|"no"| X["Take it out"]
  D -->|"unclear"| E["5 more tries, once"] --> D2{"Better now?"}
  D2 -->|"yes"| K
  D2 -->|"no"| X
  K --> A
  X --> A
```

"Clearly better" means at least 10 points up on the jobs the change is meant for. "Got worse" means a job that always passed now fails 2 of 5 tries or more.

## 3. The repairs in VAM

| Today | After |
|---|---|
| Agents hear that the workspace is `/mnt/drive9/workspace`, but file tools refuse that address | File tools accept it and treat it as the workspace. VAM's own path rules read the address the same way, so the long form can't get around a rule |
| The note about a connected service calls all its tools "ready" | It names only the tools this agent may use |
| The tool for proposing a change says "only what a refusal told you is missing" | It also covers a tool, site or connection the agent needs and doesn't have |
| To-do steps are sorted by name | They keep the order the agent wrote |
| Reading a folder answers "denied by security policy" | It says this is a folder, and how to list it |

## 4. The repairs in our test

| Today | After |
|---|---|
| Three jobs can't work with a real model | Repaired: the mid-task correction, the PDF, sheet and deck job, and the progress job |
| Jobs ask the agent to create their starting files, and stop at the card that sometimes appears | The test puts the files there itself |
| One job counts the agent's turns | It checks the result only |
| The missing-tool job names a script that doesn't exist | The script exists |
| A call refused by Vercel counts as the agent's mistake | It counts as "our fault", is tried once more, and stays out of the score. Three in a row stop the run |
| A scoring run changes the official results file by itself | Only when we ask for it |
| GitHub keeps a summary of each failed try | It keeps the full record of every try, so that we can see why |

## 5. The jobs

| Group | Jobs | Used for |
|---|---|---|
| **Tuning** | 26: the 17 of today's 31 that sometimes fail or were broken, plus 9 new ones | Every round |
| **Kept aside** | 14 new ones | Only the last check before a release. The runner refuses them in a round, so we can't tune to them by accident |
| **Easy** | The 14 that both models always pass | Only the last check, to see that nothing broke |

The 23 new jobs are everyday work: tidying and changing files, asking when something is unclear, using connected tools, making pages, and longer jobs. If you send jobs that disappointed you, they go in first. All names and data are invented, because the repo and its records are public.

## 6. Safety and cost

- Each agent runs inside a real VAM machine, so it can't see our project files or code.
- The runner allows Token Pass models with the pass key only. We also pin every call to the pass, so that it can't fall back to your credit. The pin exists only in the test build of VAM, not in the product.
- One round takes about 3% of a month's pass and two hours of machine time. The last check on both models takes about 6%. These are estimates from the first score.
- A run is started by hand. Nothing starts on a push.

## 7. When something fails

| Case | What happens |
|---|---|
| The pass runs out, or Vercel refuses | The run stops, keeps what it has and says so. It never moves to credit |
| The machine or GitHub stops halfway | That run gives no score. We start it again |
| A key shows up in a record | Nothing is uploaded, as today |
| A job turns out to be unfair | We repair it and score old and new again. We never change a job in the middle of a round |

## 8. What it changes in existing designs

| Existing | Change |
|---|---|
| Rules for how tools are described (tool-use part 1) | Extends: only allowed tools are named |
| Benchmark design | Extends: a new job set 0.9.0. The older sets stay as they are |
| Agent instructions | Builds on: changed in the rounds, one at a time |
| Routes, protocols, tables | None |

## 9. Phases

1. **BA1, repairs in VAM:** the five repairs of section 3. Size S. Depends on nothing.
2. **BA2, a test we can trust:** sections 4 to 6, then the real starting score. Size M. Depends on BA1.
3. **BA3, improvement rounds:** round 1 is "ask before deleting", then the biggest fault left each time. Ends with the last check and your decision on the release. Size M. Depends on BA2.

BA4 is the hold, on its own page.

## 10. Questions

| Question | Recommended answer |
|---|---|
| 1. When do the rounds stop? | **After six rounds, or two in a row without a gain.** Then I show you the numbers |
| 2. Should each round also be scored on GLM? | **No, DeepSeek only.** GLM joins the starting score and the last check. That halves the pass use |
