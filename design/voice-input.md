# Voice input in the chat box: design

**Approved, 25 December 2026, 1:07 AM IST, by the project coordinator, using the overnight go-ahead Roshan gave at 1:01 AM.** Roshan has not answered the questions himself. All of this is on unreleased branches and can still change. Read against VAM `95e2a10` and Squrell App `2631113`, both on `feat/models-screen`. It covers all three parts of the [approved scope](https://claude.ai/artifact/7BhdVizqDujSSjmSjSgCdJ): Hear, Fix and Control. Nothing is built, and no voice model has been tried yet.

## 1. What it solves

Long messages are slow to type, and dictation tools get your own names wrong. You press a mic in the chat box, speak, and get text with the names fixed from the thread. An admin picks the models, and VAM counts the cost.

## 2. How it works

```mermaid
flowchart TD
  A["You press the mic"] --> B{"Voice on, mic allowed, under your limit?"}
  B -->|"No"| X["A short note says why. Typing still works"]
  B -->|"Yes"| C["The app records plain sound"]
  C --> D{"How does the chosen model listen?"}
  D -->|"Recording"| E["After Stop: sound goes to VAM, words come back"]
  D -->|"Live"| F["While you speak: sound goes to VAM, words come back"]
  D -->|"Chat model that hears"| G["After Stop: sound and thread go to VAM. Heard words and fixed words come back"]
  E --> H["The fixing model corrects words, using the thread"]
  F --> H
  H --> I{"In time, and still your words?"}
  G --> I
  I -->|"Yes"| J["Fixed text in the chat box. A line below lists each change, with Undo"]
  I -->|"No"| K["Your words stay as they were heard"]
  J --> L["You press Send"]
  K --> L
```

**After Stop, step by step** (built first):

```mermaid
sequenceDiagram
  participant App as Squrell App
  participant VAM
  participant Hear as Voice model
  participant Fix as Fixing model
  App->>VAM: The recording
  VAM->>VAM: Check voice is on, your limit, length
  VAM->>Hear: Sound, with the provider key
  Hear-->>VAM: Words
  VAM->>VAM: Count seconds and cost
  VAM-->>App: Words
  Note over App: Words appear at your cursor
  App->>VAM: Words and thread id
  VAM->>Fix: Words and the last 10 messages
  Fix-->>VAM: Fixed words
  VAM-->>App: Fixed words, or your words if the check fails
```

**Live, step by step:**

```mermaid
sequenceDiagram
  participant App as Squrell App
  participant VAM
  participant Hear as Live voice model
  App->>VAM: Open the live connection
  VAM->>Hear: Open its connection, with the provider key
  VAM-->>App: ready
  loop While you speak
    App->>VAM: Sound, 10 pieces a second
    VAM->>Hear: The same sound
    Hear-->>VAM: Words so far
    VAM-->>App: text
  end
  App->>VAM: stop
  VAM-->>App: done, with all words and seconds
  Note over App: Then the fix step, as above
```

**What the mic can be doing:**

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Listening: press the mic
  Listening --> Idle: Esc, the sound is thrown away
  Listening --> Writing: Stop, or 5 minutes
  Writing --> Fixing: words arrive
  Writing --> Failed: error or no answer
  Failed --> Writing: Try again
  Failed --> Idle: Close
  Fixing --> Idle: fixed, or your words kept
```

## 3. The screens

```text
Chat box, listening
  Please check the deploy for                      <- live words, if the model can
  [+] [Model]             ● 0:12  [Cancel] [Stop]

Chat box, after the fix
  Please check the deploy for Cerebras today.
  Fixed: Seraphs → Cerebras                    [Undo]
  [+] [Model]                          [mic] [Send]

Models screen, new card for admins
  Voice                                        [off]
    Listens with   Gemini Transcribe 1   as  [Recording]
    Fixes with     GPT-OSS 120B              (or: no fixing)
    The sound goes to the first model. Your words and the last
    10 messages of the thread go to the second.
    Last 30 days   42 min, $0.31                     [Save]
```

| Part | How it works |
|---|---|
| Mic button | Beside Send. Shown only when voice is on and ready, on web, Mac and Windows. Hidden on phones, tablets and Linux desktop |
| Where words go | At your cursor. Text you typed before stays |
| While listening | The chat box can't be edited and Send is off. Stop finishes, Esc cancels |
| While fixing | You can edit or send at once. The fix is then dropped |
| Changes | Listed under the box, because a plain text box can't colour single words. Undo puts back the heard words. The line goes away when you edit them or send |
| Recording | 16 kHz, one channel, no compression. Every provider takes it, live and after Stop use the same sound, and VAM can count seconds itself. 5 minutes is 9.6 MB |

## 4. Data

| Where | Field | Type | Who writes it |
|---|---|---|---|
| `models` table | `unit_prices` | List of prices that are not per token (below) | Admin |
| `node_voice` table, one row | `enabled`, `hear_model`, `hear_as`, `fix_model`, who and when | On or off, two model record ids, and `recording`, `live` or `chat` | Admin |
| `voice_use` table, one row per model call | `user_id`, `at`, `step` (`hear` or `fix`), `model_id`, `model`, `provider`, `seconds`, `prompt_tokens`, `completion_tokens`, `cost_micro`, `ok` | Text and whole numbers | VAM |
| App memory | The recording, until its words arrive or you close it | Sound | App |

**Never stored:** the sound and the words. They are not in VAM's database, files or logs.

**One price shape for voice and pictures.** A model record gets one list, so records change once:

```json
"unitPrices": [{ "unit": "audio_minute", "micro": 6402 }]
```

The image studio later adds new units to the same list, not new fields. For example `{ "unit": "image", "tier": "2K", "micro": 50000 }`, then `video_second` for video. This lane accepts only `audio_minute`; any other unit is refused. `tier` is added with the image studio. Amounts are millionths of a dollar, like today's prices.

**Cost of a voice call:** seconds, rounded up, times the price per minute. If the record has no price per minute, VAM uses the token prices with the tokens the provider reports. If neither works, the call counts as unpriced. No price is in the code.

## 5. Interfaces

All were approved by name in the scope. The exact fields are new here.

| Route | Who | Request | Response |
|---|---|---|---|
| `GET /v1/node/voice` | Anyone signed in (`node:read`) | none | `enabled`, `hearModel`, `hearAs`, `fixModel`, `ready`, `problem`, `maxSeconds`. Admins also get `last30Days` with seconds and cost |
| `PUT /v1/node/voice` | `users:admin` or `brokers:admin`, as for models | `enabled`, `hearModel`, `hearAs`, `fixModel` (empty means no fixing) | The saved setting |
| `POST /v1/voice/transcribe` | Signed-in people (`runs:write`) | The WAV recording. `spaceId` and `threadId` in the address, used only by a chat model that hears | `text`, `seconds`, and `fixed` when the model also fixed it |
| `POST /v1/voice/fix` | Signed-in people (`runs:write`) | `text` (up to 8,000 characters), `spaceId`, `threadId`. A new chat has no thread yet, so both can be left out | `text`, `outcome` (`fixed`, `same` or `kept`), `reason` when kept |
| `GET /v1/voice/live` | Signed-in people (`runs:write`) | A WebSocket. Sound in, text out | See below |

**Live messages**

| Direction | Message | Meaning |
|---|---|---|
| App to VAM | Binary pieces | Sound |
| App to VAM | `{"type":"stop"}` | You pressed Stop |
| VAM to app | `{"type":"ready"}` | Start sending |
| VAM to app | `{"type":"text","text":"…","tail":"…"}` | All settled words so far, and the last words that may still change |
| VAM to app | `{"type":"done","text":"…","seconds":12}` | Finished |
| VAM to app | `{"type":"error","code":"…","message":"…"}` | Failed. The connection closes |

**Errors**

| Case | Answer |
|---|---|
| Not signed in, no permission, or an App key | 401 or 403 |
| Voice is off, or its model is missing, disabled or has no key | 412, with the reason |
| Not a 16 kHz one-channel WAV, or empty | 400 |
| Longer than 5 minutes | 413 |
| Over your limit | 429, with the wait |
| A thread you can't read | 404, as when reading threads |
| The provider failed or was too slow | 502 or 504 |

**Calls to providers.** Same hosts and keys as today, new addresses on them:

| Provider | Recording | Chat model that hears | Live |
|---|---|---|---|
| Vercel | Yes | Yes | Yes |
| OpenAI | Yes | Yes | Later, see question 1 |
| OpenRouter | Yes | Yes | Not planned |

**Other changes**

- `GET /v1/models` and `PUT /v1/node/models/{id}` get `unitPrices`. The model form gets "Price per minute of sound".
- `GET /v1/node/model-usage` counts voice calls in its rows and totals, and gets `audioSeconds`.
- `vam node models add` and `set` get `--price-audio-minute`.
- **Agent tools:** none added.

## 6. Permissions and safety

| Rule | How |
|---|---|
| Voice starts off | An admin picks the models and turns it on |
| Keys stay in VAM | Your own provider key first, then the organization's, as in chat |
| Limits per person | 5 minutes a recording, 10 recordings a minute, 60 minutes a day, one live connection. Fixes: 10 a minute, 300 a day |
| Limit per server | 20 live connections at once |
| The fix can't take orders | Thread and words are passed as material to read. The model has no tools |
| The fix can't answer or rewrite | VAM keeps your words if the result is much longer or shorter, or if under half of your words are still there in order. "What is the total?" can't become "The total is 42" |
| What the fixing model sees | Your words and the last 10 messages by you and the agent, 6,000 characters at most. No tool results, no files. Known secrets are masked |
| Thread access | The same check as opening the thread |
| Live sign-in | A browser can't add the usual sign-in header to a WebSocket. The web app sends the sign-in in the protocol header instead, never in the address, and VAM accepts that on this path only. VAM never writes it to a log and never repeats it in a reply header. Desktop uses the usual header |
| Leaving | A live connection ends within 30 seconds after your sign-in is removed |
| Receipts | None, because no agent runs. The message you send is a normal message |

The money limit per run does not cover voice. The daily minutes do.

## 7. Failure paths

| What happens | Result |
|---|---|
| Mic blocked or missing | A note says how to allow it |
| The voice model fails or takes over 50 seconds | "Couldn't turn that into text", with Try again. The recording is still in the app |
| The fix fails or takes over 5 seconds | Your words stay. No error |
| Nothing was heard | "I didn't hear any words". The chat box is unchanged |
| The live connection drops | Words so far stay, with a note. You press the mic to go on. No automatic reconnect at first |
| You close the app or switch chat while listening | Recording stops and the sound is thrown away |
| VAM restarts | The call fails as above. Nothing to clean up |
| The answer is lost after the provider was paid | VAM never sends the sound twice by itself. Try again is a new, counted call |
| The voice model is removed or disabled | The mic goes away. The Voice card says what is wrong |
| New app with an older VAM | No mic and no Voice card |

## 8. Issues found while reading the code

| Problem | How the design handles it |
|---|---|
| **A voice model would show up in the chat model picker.** The rule today is "makes text", and voice models do make text (`allowed_models.rs:519`, `modelAdmin.ts:68`). | A chat model must also read text. Voice models go under "Not for chats", and VAM refuses them for a run |
| **A model record can't say if a model is live or for recordings.** Both read sound and make text. | The admin picks "as Recording, Live or Chat model" on the Voice card |
| **A chat model that hears gives only fixed text,** so there is nothing to compare or undo. | VAM asks it for both: the words as heard, and the fixed words |
| **The web server allows only 1 MB per request** (`nginx.conf` sets no size). | 11 MB, on the voice address only |
| **The web app's safety rules allow no WebSocket to another server.** People can point the app at their own VAM. | Add `wss:` next to today's `https:` |
| **The Mac app has no microphone permission,** and I found no Apple signing in its release steps. | Add the permission text and entitlement. macOS may ask again after an update. Only a test on a real Mac can prove this part |
| **Usage counts only agent runs.** | Voice calls are added from `voice_use`, by the day they happened |

**What was checked:** Vercel took a 12.8 MB test upload before refusing the wrong key, so 5 minutes should fit. Real transcription, live text, speed and quality are **not** checked. They wait for the voice test. The model is an admin setting, so the result changes a choice, not this design.

## 9. What it changes in existing designs

| Piece | Effect | Status |
|---|---|---|
| Usage leaves out calls outside a run (model records, decision 5) | Deviates | Approved in the scope |
| Which models a chat can use | Extends: must also read text | Chosen by the coordinator, question 2 |
| How sign-in reaches VAM | Extends, on the live path only | Chosen by the coordinator, question 3 |
| Providers use fixed addresses (model records, decision 3) | Builds on: same hosts and keys, new paths | No approval needed |
| Model record prices | Extends with one list | In the scope. Shape chosen by the coordinator, question 4 |
| Models screen (MS3) | Extends: Voice card, one price field | In the scope |
| Usage report | Extends: `audioSeconds` | Chosen by the coordinator, question 4 |
| Live answers (`feat/live-stream`) | No change. Different code, same chat screen | No approval needed |
| Agents, their machines, saved threads, sending a message | No change, so no new guest image | None |

## 10. Phases

1. **VI1, VAM hears a recording** (VAM, M): the price list, the voice setting, `transcribe` for voice models on three providers, limits, counting and the usage report. Needs `feat/models-screen`.
2. **VI2, VAM fixes the words** (VAM, S): `fix`, its checks, and chat models that hear. Needs VI1.
3. **VI3, the mic in the app** (Squrell App, M): mic, recording, change line with Undo, Voice card, price field, Mac permission. Can be built beside VI1 and VI2 with a stand-in server, then tested against both.
4. **VI4, VAM hears live** (VAM, M): the live connection, with Vercel. Needs VI1. Can run beside VI3.
5. **VI5, live words in the app** (Squrell App, M): web and desktop. Needs VI3 and VI4.

After VI3 you have a complete feature: speak, Stop, fixed text.

**Branches.** `feat/voice-input` in both repos starts from main and merges `feat/models-screen`. It does not need `feat/live-stream`, which is still being built and shares no voice code. If live answers reach the app first, merge them in before VI5, because both change the chat screen.

**Later, tracked:** live straight from OpenAI, sending names from the thread to the voice model, automatic reconnect, coloured words inside the box, limits an admin can change, a voice command in the CLI, and the rest of the scope's "out" list.

## 11. Questions and answers

The coordinator answered yes to all seven for Roshan. **Questions 1 to 4 go beyond the scope he approved,** so they are listed for him in the morning summary.

1. **May live text start with Vercel only?** Yes. Vercel already carries live models from Google, OpenAI, AssemblyAI and others. The scope named OpenAI as a first provider too. It still works for recordings, and its own live connection comes later. *Beyond the scope.*
2. **May VAM refuse voice models as chat models?** Yes. They can't read a text message, so such a run can only fail. *Beyond the scope.*
3. **May the live path accept the sign-in in the protocol header?** Yes. The other ways are putting it in the address, which gets logged, or a new route for one-time passes. *Beyond the scope.*
4. **One price list for voice, pictures and video, plus `audioSeconds` in the usage report?** Yes. *Beyond the scope.*
5. **Are the limits right: 60 minutes a day per person, 10 recordings a minute?** Yes. At about $0.0064 a minute, that is at most $0.39 a day each.
6. **Show changes in a line under the box, not coloured inside it?** Yes for the first version.
7. **May the organization's admins change the voice setting, not only the operator?** Yes, the same as for models.

## 12. Status

Scope approved by Roshan. Design approved for him by the coordinator. Next: the specs for VI1 and VI3.

**Sources:** [Vercel speech to text](https://vercel.com/docs/ai-gateway/modalities/speech-to-text), [Vercel model list](https://ai-gateway.vercel.sh/v1/models), [OpenRouter speech to text](https://openrouter.ai/docs/guides/overview/multimodal/stt) (read through search results, the site is blocked here), [microphone entitlement on macOS](https://developer.apple.com/forums/thread/696384).
