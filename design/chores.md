# Chores: design

You ask your assistant for something that needs a setting. It fills in the form, and you confirm it on a card in the chat. This page has the [approved scope](https://claude.ai/artifact/FkxDTfy3FWZuyZ67VugUfL) as its base.

**Approved by Roshan, 27 December 2026, 12:46 AM IST** ("go with the recommendations"), after each of the seven choices by name (questions 1 to 4 and 6 to 8) was put to him with a recommendation. Read against the rc.10 release branch; nothing was run. Nothing is built yet.

> **Three things I found that change the picture**
>
> 1. **You don't need an admin for your own network secret.** The scope said only company secrets work for the network. In the code, a personal secret works too, but only for your own agents. So the card can offer "Only me" (question 1).
> 2. **Squrell PA has no draft you can change,** because it comes from the marketplace. So "allow a website or a tool" must name one of your own agents (question 2).
> 3. **When an admin finishes a request, the assistant does not start again by itself.** You get a notification, and you tell it to go on.

## 1. What it solves

Today an agent tells you what is missing, and you go and find the right screen. After this, you confirm it where you are, and the work goes on.

VAM can also send a secret in only two ways today, and it guesses which one from the secret's name. Many services need something else. After this, you choose the **key type**, and marketplace connectors can use the same types.

## 2. How it works

```mermaid
flowchart TD
  ASK["You: add a secret for our bank API"] --> AG["Squrell PA fills in the form"]
  AG --> CHK{"VAM: is this form open to it,<br/>and is the request valid?"}
  CHK -->|"no"| WHY["The assistant gets the reason,<br/>or gives you a link to the right screen"]
  CHK -->|"yes"| CARD["Card: name, website, who can use it"]
  CARD -->|"you refuse"| STOP["Nothing changes"]
  CARD -->|"you confirm"| R{"May you make<br/>this change?"}
  R -->|"yes"| SAVE["Saved with your rights"]
  SAVE --> GO["The assistant goes on"]
  R -->|"no"| ADM["Goes to your admin.<br/>The assistant goes on without it"]
  ADM -->|"the admin confirms"| NOTE["You get a notification"]
```

**Adding a secret, step by step.** The value never passes through the agent.

```mermaid
sequenceDiagram
  participant You
  participant App
  participant VAM
  participant PA as Squrell PA
  You->>PA: Add a secret for our bank API
  PA->>VAM: propose_change: name, website, only me
  VAM->>VAM: check, then write the card
  VAM-->>App: card with the secret form
  You->>App: type the value, press Save
  App->>VAM: save the secret (existing route)
  App->>VAM: confirm the card (existing route)
  VAM->>VAM: is the secret really there, for this website?
  VAM-->>PA: saved, and how to use it without seeing it
  PA-->>You: Done. I go on with your work
```

**The four chores**

| Chore | What you do on the card | When it works |
|---|---|---|
| **Add a secret** | Type the value | At once, also in the chat that asked |
| **Connect an account** | Sign in, or type the account's key | At once |
| **Allow a website or a tool** for one of your agents | Confirm | After you release that agent. The card says so and links to it |
| **Pin or unpin an app** | Nothing. The chat shows what was done, with **Undo** | At once |

**Where you ask.** In a chat with Squrell PA. A chat beside another agent's app is answered by that agent, which can't do chores yet. Squrell PA can still pin that app for you.

If Squrell PA itself needs a website, it uses what exists: a request to an admin, for this task only.

**A card's life**

```mermaid
stateDiagram-v2
  [*] --> Waiting
  Waiting --> Done: you confirm
  Waiting --> Refused: you refuse
  Waiting --> WithAdmin: you confirm, an admin must finish
  Waiting --> Expired: no answer in 1 hour
  WithAdmin --> Done: admin confirms
  WithAdmin --> Refused: admin refuses
```

**Everything else** gets a link: policies, people, models, releasing an agent. A link in the chat to a Squrell screen then opens inside the app. Today it opens a new tab.

### Key types

The form asks for the type first, and then only for what that type needs. The assistant fills in all but the secret, and you can change it.

| Key type | You fill in | What VAM does at each call | Today |
|---|---|---|---|
| **Bearer token** | Token | Sends it after the word `Bearer` | Works only if the agent writes `Bearer` itself |
| **Header** | Header name, optional text before the key, key | Sends it in that header | Only `x-api-key` or `Authorization` |
| **User name and password** (Basic) | Both | Joins and encodes them | You encode it yourself |
| **Client id and secret** (OAuth client credentials) | Both, the token address, optional scopes | Gets a short-lived token and sends that | Not possible |
| **Google service account** | The key file, scopes | Signs a request to Google, gets a short-lived token and sends that | Not possible |
| **AWS key** | Access key id, secret key, region, service | Signs each request. The key itself is never sent | Not possible |
| **Your own account** (OAuth or MCP) | You sign in | Sends your token | Works: "Connect an account" |

Under the form, an example request shows how the call will look, with the secret hidden.

```mermaid
flowchart TD
  AG["Agent's machine<br/>sends only a stand-in text"] --> GATE["VAMD: right website,<br/>secure connection?"]
  GATE -->|"no"| NO["Refused.<br/>The secret is not read"]
  GATE -->|"yes"| T{"Key type"}
  V[("VAMD's vault")] --> T
  T -->|"Bearer, Header, Basic"| PUT["Put it in the header"]
  T -->|"Client id and secret, Google"| TOK["Get a short-lived token,<br/>keep it in VAMD's memory"]
  T -->|"AWS"| SIGN["Sign the finished request"]
  PUT --> WEB["The service"]
  TOK --> WEB
  SIGN --> WEB
  WEB --> CLEAN["VAMD removes the secret or token<br/>from the answer if it appears"]
  CLEAN --> AG
```

VAMD already does this swap for simple secrets, and already gets a fresh token for Microsoft 365 just before a call. The new types use these two places.

**In the marketplace.** A connector's file names its key type, so a developer can publish a connector for a new service without new VAM code. Today a file can only use a sign-in or one API key.

| Key type in a connector | Who enters it |
|---|---|
| Bearer, Header, User name and password | Each person, for their own account |
| Client id and secret, Google, AWS | An admin, once, when switching the connector on. Everyone allowed to use it then works through that company account (question 7) |

**Not in the first version:** a key in the request's body, Google IAP, other signed-token (JWT) services, several headers in one secret (use two secrets), a limit to certain paths, temporary AWS keys, and a Test button. A key in the web address stays refused for connectors, because addresses end up in logs. Database passwords also stay out, as decided before.

## 3. Data

No new table. VAM writes all of these, and older secrets keep working as they do now.

| Where | New field | Type | Meaning |
|---|---|---|---|
| `change_proposals` | `website` | text | The one website a secret may go to |
| `change_proposals` | `for_whom` | `me` or `everyone` | Whose secret it is |
| `change_proposals` | `proposed_by` | text | The agent that asked. The existing `agent_urn` becomes the agent that changes |
| `change_proposals` | `auth` | JSON | The proposed key type and its settings. Never a secret |
| `host_secrets` | `auth` | JSON, may be empty | Key type and settings: header name, user name, client id, token address, scopes, region, service. Empty means today's rule |
| Connector file | `provider.kind` | text | New: `basic`, `client_credentials`, `google_service_account`, `aws` |
| Connector file | `connection.holder` | `user` or `org` | `org` is refused today. Allowed for the three company types |
| Connector file | `mcp.auth` | header name and text before the key | For MCP servers that don't take a bearer key |

Each type has exactly one secret part, and it stays encrypted in the vault as today. Short-lived tokens are kept only in memory.

The secret's value is never in `change_proposals`, the chat, the receipt or a log. Pins, places and dashboards are kept by [App home](https://claude.ai/artifact/L5Q6pssVPjKnQh33shh8Js), not here. `pin_app` and the app's own routes use the same function there. Undo puts a pin back with its places, size and position.

## 4. Interfaces

**No new route.** Two built-in tools:

| Tool | Input | Answer to the agent | Asks first? |
|---|---|---|---|
| `propose_change` (exists) | Today: `change`, `target`, `reason`. New: `website`, `forWhom` and `auth` (key type and settings) for a secret, `agent` for a website or a tool | `applied`, `approved`, `sent`, `refused` or `failed`, as today. For a secret also the stand-in text and the header to use | Always, with a card |
| `pin_app` (new, approved) | `app`, `action` (pin or unpin), `place` (sidebar or a dashboard's name) | The place before and after | No. Undo in the chat |

**Existing routes that change**

| Route | Change |
|---|---|
| `GET /v1/change-requests` | Each row also gives `website`, `forWhom` and `proposedBy`, so an admin sees the full request |
| `PUT /v1/secrets`, `PUT /v1/org/secrets`, `PUT /v1/apps/{id}/secrets/{name}` | Optional `auth`. Without it, a saved secret keeps its type. A wrong or missing setting gets 400 with the field's name |
| `GET` on the same secrets | Also gives `auth`, without the secret |
| `PUT /v1/connectors/{id}/connection` | Also takes a user name and password |
| `PUT /v1/connectors/{id}/node` (admin) | Also takes a Google key file or an AWS key. It takes a client id and secret already |
| `POST /v1/change-requests/{id}/decide` | An admin who approves a company secret before saving its value gets 409 "Save the value first" |

**The card** (`vam.change_proposal`) also gets `form` (secret, connect or none), `website`, `forWhom`, `agentName` and a line on whose words are in the chat. The app draws its secret form and Connect button inside it, as it does today when a call is refused. The same form, with the key types, is also in Settings.

**What the agent is told when VAM says no**

| Case | Answer |
|---|---|
| The secret's name exists already | "Choose another name. Changing a secret is done in Settings" |
| No website, or not one exact public address | "Give one website, like api.bank.com" |
| The account is connected already | "Nothing to ask" |
| The account is not switched on for your company | "An admin must switch it on first", with the link |
| Not an agent you can see | "Agent not found" |
| Scheduled or started by another agent | "A person must be in the chat" |

## 5. Permissions and safety

- **Who may ask.** Two conditions, both checked by VAM: the agent's published rules name the tool, and it is your chosen assistant. Other agents stay as they are today.
- **Your rights only.** Confirming never gives you a right you lack.
- **VAM writes the card.** Only the reason is the agent's, and it is labelled so. The website is shown in full, in large type.
- **One website for each secret.** No wildcards, and only over a secure connection.
- **The token address is shown as large as the website,** because the client secret is sent there. If it is on another domain than the website, the card warns you. For Google it is always Google's own address, whatever the key file says.
- **The agent gets no token and no signature.** VAM removes the secret, its encoded form and any token from answers.
- **A company connector acts as the company, not as you.** Who may use it follows the agent's access rules, and the receipt names the person who ran it.
- **A connector's file can't hide where a key goes.** The admin sees its key type, websites and token address before switching it on, and again if an update changes them.
- **A secret does not open a website.** An agent still needs its own permission to reach it. The card says who can use it: "any of your agents that may reach this website", or "any agent in your company that may".
- **Model keys and VAM's own secrets are refused** by name.
- **Someone else's words.** If a colleague's or a suspicious text is in the chat, the card says so.
- **"Always allow" is never offered** for a chore.
- **Limits.** Three cards for each run and no repeat for a day after a refusal, as today. Ten pin changes for each run.
- **Receipt.** What was asked, who decided and the result. Never a value.

## 6. Failure paths

| What happens | Result |
|---|---|
| The secret can't be saved | The card stays open with the reason. The assistant still waits |
| Saved, but the app closes before confirming | The card is still there. It sees the saved secret and offers **Continue** |
| Sign-in is cancelled | The card stays open |
| No answer in one hour | The card closes, as other cards do. A secret you saved stays |
| The service refuses the client id and secret, or the token address doesn't answer | The call fails with that reason, without the secret. VAM doesn't keep trying |
| A secret is changed or deleted | Its short-lived token is dropped at once |
| VAM restarts | It gets a new token at the next call |
| An older app saves a secret | A new secret works as today, chosen by name. A saved key type stays |
| An older node gets a connector with a new key type | It refuses the connector. So nodes are updated first |
| You stop the run | The card closes. Nothing changes |
| The agent or your access to it is removed | Confirming fails with the reason. Nothing changes |
| Undo after the app or dashboard was deleted | "This app is gone", and nothing changes |
| An older app shows a new card | It can't draw it. So Squrell PA gets chores last, after nodes and app are updated |

## 7. What it changes in existing designs

| Design | Effect | |
|---|---|---|
| Agent-proposed changes: only what a skill declares | Deviates | **Approved** in the scope |
| Agent-proposed changes: only the asking agent's own permissions | Deviates: also another agent of yours | **Approved** (2) |
| Agent-proposed changes: you confirm first, then find the form | Extends: the form is on the card | Approved in the scope |
| Switching it on for each run | Extends: a rule in the agent's listing also does it | **Approved** (3) |
| Admin queue | Extends: three fields and one refusal | **Approved** (4) |
| Secrets for the machine's network | Extends: a new secret also reaches a chat that is already open | |
| Secrets for the machine's network | Extends: the key type is chosen, not guessed from the name | **Approved** (6) |
| Connectors: "Sign", a third way to use a key, marked "later" | Builds on: AWS is the first | **Approved** (6) |
| Connectors: only a person can hold a connection | Deviates: a company can too | **Approved** (7) |
| Connectors: other marketplaces may use only a sign-in or an API key (D26) | Extends: the new key types too, after an admin approves | **Approved** (8) |
| Task-only websites, always allow, decision cards | Used as they are | |
| Pins | Builds on App home | |

## 8. Phases

| | Phase | Outcome | Size | Depends on |
|---|---|---|---|---|
| KT1 | Simple key types | Bearer, Header, and User name and password work in VAM and in the Settings form | M | rc.10 code |
| CH1 | Secrets and accounts in VAM | An assistant can propose any secret or account, and VAM checks it | M | KT1 |
| CH2 | The card in Squrell App | You type the value or sign in on the card, and so does an admin. Links open inside the app | M | CH1 |
| CH3 | Switch it on for Squrell PA | Squrell PA offers chores and knows when to give a link | S | CH2, Today's Squrell PA update |
| CH4 | A website or tool for your agents | You confirm, and that agent's draft changes | S to M | CH2 |
| KT2 | Short-lived tokens | Client id and secret, and Google service account | M | KT1 |
| KT3 | AWS | VAM signs AWS requests | S to M | KT1 |
| KT4 | Key types in marketplace connectors | A connector's file names its key type, and an admin can enter a company key once | M | KT2, KT3 |
| CH5 | Pin and unpin from the chat | "Pin this to my sidebar" works, with Undo | S | AH4 in App home (named dashboards and places) |

**Order.** KT1, CH1, CH2 and CH3 one after another. KT2 and KT3 can run beside CH1, and their fields show up in the same form. A service that needs only a simple type doesn't wait for them.

**Where it is built.** Lane `feat/chores`, cut from the rc.10 branch in all three repos. The lane takes in `main` once rc.10 is released, and the app and marketplace branches are cut then. It ships in the release after rc.10.

## 9. Choices, all approved as recommended

1. **By name: should a new secret be "only me" unless you say it is for everyone?** Answer: yes. You finish it alone, and fewer people can use it. "Everyone" needs an admin.
2. **By name: may Squrell PA propose a website or a tool for another agent of yours?** Answer: yes, with your confirmation. Otherwise this chore can't work, since Squrell PA has no draft to change.
3. **By name: how does VAM know who may do chores?** Answer: the agent's listing must ask for it, and it must be the assistant you chose. That is Squrell PA today. A company that publishes its own assistant can use it too. Naming Squrell PA inside VAM would block that.
4. **By name: may the admin list show the website, who it is for and which agent asked, and refuse an approval with no value?** Answer: yes. Without it, an admin approves without seeing where a secret goes.
5. **Is it fine that you say "go on" after an admin finishes a request?** Answer: yes for now. Starting a chat again by itself can come later.
6. **By name: may secrets have the first six key types in the table, through one new optional field on the existing secret routes?** Answer: yes, simple types first. The rest of the list in your recording comes when a real service needs it.
7. **By name: may an admin enter one company key for a connector, which everyone allowed then uses?** Answer: yes, only for client id and secret, Google and AWS. These keys belong to a company account, not to a person. The service then sees the company, and VAM's receipt shows who it was.
8. **By name: may connectors from other marketplaces use the new key types?** Answer: yes, with the same admin approval as today. Otherwise only Squrell could publish them.
