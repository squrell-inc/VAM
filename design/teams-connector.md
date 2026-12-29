# Teams in the Microsoft 365 connector: design

Agents read your Teams chats and send messages as you, each one after your press. The 8:45 round then includes Teams.

27 December 2026. Base: the [approved scope](https://claude.ai/artifact/LaCPrQ6o6kipdWkuCuRuFt). I read the code of the Chores lane (VAM `9c616c3f`, vam-marketplace `3dedf592`), because this work comes after it. Nothing was run, and no real Teams account was tried.

**Approved by Roshan, 27 December 2026, 2:19 PM IST,** with all recommended answers. Record: `design/teams-connector.md` on `feat/assistant` in VAM.

> **Four things I found that go beyond the scope (all approved)**
>
> 1. **Mail does not have to stop.** VAM can renew each sign-in with the list that person agreed to. Then mail goes on, and a person signs in again only to get Teams.
> 2. **One open slot is not enough.** A chat needs one. A channel needs two, and a reply in a channel needs three.
> 3. **The "other people's words" mark would break the 8:45 round.** Today it would travel with the report into the Today chat, and pause it for good. I suggest it stays in the chat that read the messages.
> 4. **A prepared thread needs one new field,** so the app can show the question in it.

## 1. What it solves

Work arrives in Teams, and your agents can't see it. After this, you ask what you missed, answer once in Squrell, press Send, and the reply is in Teams under your name.

## 2. How it works

```mermaid
flowchart TD
  U["You ask, or the 8:45 round asks"] --> E["Executive assistant"]
  E --> R["Read tools: chats, one chat, search, find"]
  R --> V["VAM adds your sign-in.<br/>The agent never sees it"]
  V --> T[("Microsoft Teams")]
  R --> M["VAM marks this chat:<br/>other people's words"]
  E --> S["teams_send"]
  S --> C{"Card: who gets it, exact words"}
  C -->|"Deny"| X["Nothing is sent"]
  C -->|"Send, or edit then send"| N{"Name on the card =<br/>name in Teams now?"}
  N -->|"No"| X2["Not sent. The agent is told<br/>the real name and asks again"]
  N -->|"Yes"| V
```

**Sending, step by step**

```mermaid
sequenceDiagram
  participant You
  participant EA as Executive assistant
  participant VAM
  participant Teams
  EA->>VAM: teams_send: chat, name, message
  VAM-->>You: Card with the name and the words
  You->>VAM: Send (you may edit the words)
  VAM->>EA: allowed, with your words
  EA->>Teams: who is in this chat?
  Teams-->>EA: names and addresses
  EA->>EA: same as on the card?
  EA->>Teams: post the message
  alt answer arrives
    Teams-->>EA: message id
    EA-->>You: Sent
  else no answer
    EA->>Teams: is my message there?
    EA-->>You: Sent, or "not sure, please look"
  end
```

**A message that needs you, in the 8:45 round**

```mermaid
stateDiagram-v2
  [*] --> Listed: found in Teams
  Listed --> Asked: your input is missing
  Asked --> Card: you answer in Squrell
  Listed --> Card: you say "start 3"
  Card --> Sent: you press Send
  Card --> Listed: you press Deny
  Sent --> [*]: item cleared
```

## 3. Data

| Where | New | Who writes it |
|---|---|---|
| `spec/connectors/microsoft-365.json` | Version 1.1.0 with eight more permissions (below) | Squrell, in the code |
| Tool description (`ToolSpec`) | `bringsOutsideWords`, yes or no. Default no | The skill's author |
| `paused_marks` | A new cause, `others` | VAM |
| New table `prepared_threads` | thread, workspace, owner, the run and chat that opened it, `key`, `message` (at most 4 KB), time | VAM, from `open_thread` |
| `threads` | A new kind of origin, `prepared` | VAM |

**The permissions.** All act only as the signed-in person.

| Permission | For |
|---|---|
| `Chat.Read` | List, read and search chats |
| `ChatMessage.Send` | Send in a chat |
| `Chat.Create` | First message to someone. Microsoft returns the old chat if there is one |
| `Team.ReadBasic.All`, `Channel.ReadBasic.All` | Names of your teams and channels |
| `ChannelMessage.Read.All` | Read and search channels you are in. Always needs an admin |
| `ChannelMessage.Send` | Post and reply in a channel |
| `User.ReadBasic.All` | Find a colleague by name |

We ask for no permission to edit or delete messages, or to read files.

## 4. Interfaces

**Five tools** in a new skill, `m365-teams`, next to `m365-mail`.

| Tool | You give | You get | Asks you? |
|---|---|---|---|
| `teams_chats` | `since?`, `unreadOnly?`, `top?` (at most 20) | Chats with name, people, last message, unread or not | No |
| `teams_read` | `where`, `since?`, `top?` (at most 25) | Messages: who, when, text | No |
| `teams_search` | `query`, `from?`, `since?`, `top?` | Messages, and the chat each is in | No |
| `teams_find` | `name`, `kind` (person, team, channel, chat) | Matches with their exact name | No |
| `teams_send` | `to`, `toName`, `message` (at most 4,000 characters) | `sent`, or why not | **Every time** |

- `where` and `to` are ids from the other tools: a chat, a person, a channel, or one post in a channel.
- `toName` is the name as Teams has it. A person is shown with their address: "Ravi Kumar (ravi@example.com)". A group is shown by its title and people.
- On the card you can edit only the message, not who gets it.
- Messages are plain text. No @mentions or formatting yet.

**Open slots in an allowed address.** A slot stands for exactly one part of the address, never for more.

```mermaid
flowchart LR
  A["Allowed:<br/>/v1.0/chats/{id}/messages"] --> B["POST /v1.0/chats/19:abc/messages"]
  B --> OK["Goes out"]
  A --> C["POST /v1.0/chats/19:abc/members"]
  C --> NO["Refused by VAM"]
```

`teams_send` may write to these four addresses only:

- `/v1.0/chats`
- `/v1.0/chats/{id}/messages`
- `/v1.0/teams/{id}/channels/{id}/messages`
- `/v1.0/teams/{id}/channels/{id}/messages/{id}/replies`

**A new built-in tool, `open_thread`.** It opens a thread for the person the agent works for. No run starts and nobody is messaged.

| | |
|---|---|
| Input | `title` (at most 80 characters), `message` (the question, at most 4 KB), `key` (for example the Teams chat) |
| Output | `threadId`. If an unanswered thread with the same `key` exists, that one |
| Asks you? | No. It only adds a thread to your own workspace |
| Who may use it | An agent whose listing allows it: in a run you started, your own schedule, or the report of a hand-off |
| Refusals | `open_thread_not_allowed`, `open_thread_limit` (five from one chat in 12 hours), `open_thread_too_long` |

**No new API route.** The existing thread read (`GET /v1/workspaces/{id}/threads/{thread}`) gets one new field, `prepared`: the message, the time, and the chat it came from. The app shows it as the assistant's first message. When you answer, VAM puts the message in front of your words, marked as data.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Nothing is sent without your press | `teams_send` demands a card each time. "Always allow" can't skip it |
| The right person gets it | The tool looks up the chat and compares names just before it sends. People from outside your company are marked on the card |
| A colleague's message can't use your saved choices | Tools that read chats or mail carry the mark. VAM sets the pause before the tool runs |
| The sign-in stays hidden | As today for mail |
| No mass messages | One recipient for each card |

**The mark, and why it should stop at the report**

```mermaid
flowchart LR
  T["Teams and mail"] --> E["Executive assistant's chat:<br/>Always allow paused"]
  E -->|"report"| P["Today chat"]
  P --> A["If the mark travels: a card for every<br/>hand-off and list change, for good"]
  P --> B["If it stops here (suggested):<br/>the round works as today"]
```

- **What you give up:** a trick in a Teams message could be repeated in the report. Then the assistant could use what you always allow in the Today chat: hand a job to another agent, or change the list. Sending still shows a card.
- This is no worse than today, because mail has no mark at all now.

**Two limits to know.** The name check is done by our skill on the agent's machine, not by VAM itself. And messages an agent reads go to its AI model and stay in the chat's history, as mail does.

## 6. Failure paths

| What happens | Result |
|---|---|
| You signed in before the update | Mail goes on. A Teams tool says "Reconnect Microsoft 365 to use Teams" |
| The admin has not approved yet | People already signed in keep mail. A new sign-in stops at Microsoft's "needs admin approval" page |
| People joined or left the group while the card waited | Not sent if the name on the card is no longer right |
| Microsoft doesn't answer a send | The tool looks for your message once. If unsure, it says so and never sends again by itself |
| The machine crashes after Send | VAM records "outcome unknown". Another try shows a new card |
| Microsoft says "too many requests" | Reads wait and try once more. A send is reported as not sent |
| Teams fails in the 8:45 round | The list still gets mail and meetings, and says that Teams is missing |
| Nobody answers a card | It ends after one hour, as today. The item stays on the list |

## 7. What it changes in existing designs

| Existing | Change | |
|---|---|---|
| Connector design: renewing a Microsoft sign-in asks for the full list in the file | Asks for the list the person signed in with | **Approved 27 December** |
| Connector design: a write names one exact address | One to three open slots. The scope said one | **Approved 27 December** |
| Always allow: a report brings its pause along | The new `others` pause stops at a report. The other causes still travel | **Approved 27 December** |
| Thread read | New field `prepared` | **Approved 27 December** |
| Always allow: other people's words | Extends, to Teams, mail and calendar reads | Approved in the scope |
| Colleague requests: threads with no run | Builds on | |
| Today skill: 8:45 round | Extends. Same hand-off, so still two a day | |
| 28 November: no Teams for pinging people | You may send when you ask and approve | Approved in the scope |

**In the 8:45 round,** the Executive assistant reads chats changed since the last round, not channels. Teams is one more source line in the round, as the [assistant design](https://claude.ai/artifact/AtDs5tCuvprdHKuYzEsGBy) describes. It is asked together with mail, with at most ten items for both. Where your input is missing, the item's next step says so: "Needs you: how many units, and by when?"

**Your answers.** At first, the morning message asks all open questions in one thread, and you can answer up to four at once. Later (TM6), each one gets its own prepared thread.

## 8. Phases

All in the shared lane `feat/assistant`.

| Phase | Outcome | Size | After |
|---|---|---|---|
| **TM1** Connector and rules (VAM) | New permissions, mail goes on, open slots, the mark | M | Chores is in the lane |
| **TM2** Read Teams (listing) | Four read tools, and the mark on mail | M | TM1 |
| **TM3** Send in Teams (listing) | `teams_send` with its card and name check | M | TM2 |
| **TM4** Teams in the round (listing) | Teams on the list, all questions in one thread | S | TM3, own sources, ten-day trial |
| **TM5** Prepared threads (VAM) | `open_thread` and the `prepared` field | M | TM1 |
| **TM6** A thread per message (app and listing) | Up to five prepared threads a round | S | TM4, TM5 |

**Going live, in this order:** permissions at Microsoft (done), update the nodes, update the app, then the listing. People sign in again when they want Teams.

**The real test:** you do it. The Microsoft side is ready: on 27 December you added the eight permissions to Squrell's app and approved them for your organization. Still needed is a second Teams account that can receive test messages.

**Later, tracked:** @mentions and formatting, channels in the round, scanning Teams text for tricks so a bad one does pause the Today chat, and tidying prepared threads nobody answered.

## 9. Questions

All answered with yes, 1 to 4 by name.

1. **May VAM renew a Microsoft sign-in with the list the person agreed to?** Recommended: yes. Mail then doesn't depend on the order of steps.
2. **May an allowed address have up to three open slots?** Recommended: yes. With one, agents can't post in channels.
3. **May the new pause stop at a report?** Recommended: yes. Otherwise the 8:45 round asks at every step.
4. **Is the new field `prepared` on the thread read fine?** Recommended: yes. Without it, the app can't show the question.
5. **Chats only in the 8:45 round?** Recommended: yes. Ask about a channel whenever you want.
6. **Is it fine that you can't change who gets a message on the card?** Recommended: yes. Deny it and name the right person.

## 10. Next

Approved. The first spec is TM1. Its build waits until Chores is in the lane.

**Sources at Microsoft,** read through search results because this workspace can't open the site: [permissions](https://learn.microsoft.com/en-us/graph/permissions-reference), [send in a chat](https://learn.microsoft.com/en-us/graph/api/chat-post-messages?view=graph-rest-1.0), [create a chat](https://learn.microsoft.com/en-us/graph/api/chat-post?view=graph-rest-1.0), [list chats](https://learn.microsoft.com/en-us/graph/api/chat-list?view=graph-rest-1.0), [search](https://learn.microsoft.com/en-us/graph/api/resources/search-api-overview?view=graph-rest-1.0). The test account confirms them.
