# Themes: design

An admin picks a look and a colour once, and every app wears it. Apps follow light and dark without losing what you typed. The agent still picks no colours, except one name from a list.

27 December 2026. Part 2 of the approved scope [Better looking apps](https://claude.ai/artifact/1q87U3jYZpKvdLG9551HC7). It builds on [components and light loading](https://claude.ai/artifact/7Z4MBeCcVpP1z2BnA1HtoX). Read against `feat/app-look` in VAM (`584a0043`) and `feat/app-home` in the Squrell App (`7edcef0c`).

**Approved by Roshan, 27 December 2026, 6:22 PM IST**, with yes to questions 1 to 3.

## 1. What it solves

VAM can store a company theme, but no screen sets it. Apps stay white when the Squrell App is dark. You can try the five looks in the [theme editor](https://claude.ai/artifact/Y3m9hUVAHJ95zxAV1jcH8b).

The [design page](https://claude.ai/artifact/5ffB3Up9gDJaiFNPcjhX9U) has a picture of the five colour sets.

## 2. How it works

**VAM keeps the choices. The Squrell App works out the colours when it draws.** So there is one place with the colour rules, and a preview needs no trip to VAM.

```mermaid
flowchart TD
  AD["Admin: look, colour,<br/>logo, font"] -->|"saved"| V1["VAM:<br/>company theme"]
  AG["App's owner tells the agent<br/>'make it teal'"] -->|"new app version"| V2["VAM: writes 'teal'<br/>on the page it draws"]
  ME["You: light or dark,<br/>spacing, contrast"] -->|"saved"| V3["VAM:<br/>your settings"]
  V1 --> J{"Which main colour?"}
  V2 --> J
  V3 --> J
  J -->|"app has a listed one"| C1["App colour"]
  J -->|"you have your own theme,<br/>and the admin allows it"| C2["Your colour"]
  J -->|"otherwise"| C3["Company colour"]
  C1 --> M["Squrell App works out light, dark<br/>and high contrast shades"]
  C2 --> M
  C3 --> M
  M --> K{"Readable on every<br/>background?"}
  K -->|"no"| S["Shift the shade"] --> K
  K -->|"yes"| D["The app is drawn"]
```

**When you switch to dark with a half-filled form:**

```mermaid
sequenceDiagram
  participant You
  participant App as Squrell App
  participant Frame as Open app
  participant W as Widgets
  participant VAM
  You->>App: Choose Dark
  App->>Frame: Message: dark, contrast, spacing
  Frame-->>You: New colours. Your text, tab and place stay
  App->>W: Draws them again (they hold nothing you typed)
  App->>VAM: Saves your choice
  alt VAM can't be reached
    App-->>You: The choice stays on this device
  end
```

## 3. What I tested

In Chromium, with our real page files and a copy of our script that knows the new message. The Mac app is not tested.

| Question | Result |
|---|---|
| **Can any company colour end up unreadable?** | No. I tried 4,096 colours in all five looks, light, dark and high contrast. Every text and button passed: 4.5 to 1, or 7 to 1 in high contrast |
| **Does switching lose what you typed?** | No. The text and the open tab stayed, and the page did not reload |
| **How long do 20 widgets take to switch?** | About 0.13 seconds |
| **Does printing from dark waste ink?** | No. It prints light |
| **What does it add to each page?** | About 5 KB in memory. Nothing extra is downloaded |

## 4. The look

- **Five looks:** Clean, Paper, Soft, Slate and Bold. A look sets the backgrounds, corners, shadows, lines, fonts and the menu's style.
- **A pale colour**, such as yellow, stays on buttons with dark text. Links use a darker shade of it.
- **Charts** start with the main colour, then use up to four calm colours, never red or amber. I checked the order for colour-blind readers, with eight main colours.
- **Good, careful and bad** stay green, amber and red in every look.
- **Fonts:** Clean keeps today's font, not the one in the editor, because it is a quarter smaller. Paper needs two fonts, so each widget holds about 86 KB instead of 35.

**What stays light:** documents, slides, print, and pages an agent wrote as plain HTML. They may hold fixed colours that dark would hide. Inside a dark app, an HTML piece written by the agent sits on a light panel, and so does the logo.

## 5. Data and interfaces

**`GET` and `PUT /v1/node/theme`** (exists). Four new fields:

| Field | Values | When missing |
|---|---|---|
| `look` | `clean`, `paper`, `soft`, `slate`, `bold` | Clean, with the colours already saved |
| `appAccents` | The colour names apps may use. Empty means none | All eight |
| `ownThemes` | `true` or `false` | `false` |
| `motion` | `normal`, `calm`, `none` | `normal` |

The colour, logo and fonts use the fields that exist. **No dark set is stored**, though you approved one: the Squrell App has to work out the shades anyway for app colours and high contrast.

**`GET` and `PUT /v1/me/theme`** (new, approved). A table `user_theme` with one row per person: user, settings, time.

```
{ "mode": "system", "contrast": "normal", "spacing": "compact",
  "own": { "look": "slate", "brand": "#334155" } }
```

- `mode` is `system`, `light` or `dark`. `contrast` is `normal` or `high`. `spacing` is `normal` or `compact`. `own` may be left out.
- `PUT` replaces everything. `GET` before the first save gives the defaults.

**`page.json`**: one line, `"accent": "teal"`. The names are blue, teal, green, amber, red, pink, violet and grey. They are fixed, so an app shared with another company still works.

**The message to the frame** (approved for light and dark): `look`, with `mode`, `contrast` and `spacing`. The last two were question 1.

## 6. Who may do what

| Action | Who | Refused with |
|---|---|---|
| Read the company theme | Everyone signed in | 401, 403 |
| Change it | Admins, as today | 403 |
| Read or change your settings | Only you. There is no way to name another person | 401. 403 for a key without a user |
| Give an app a colour | The app's owner, through the agent | Publishing stops on an unknown name, and lists the eight |

- A wrong value gives 400 and changes nothing.
- The theme's audit record names the changed fields, as today. Personal settings write no audit record, like notification settings.
- The frame accepts only the listed words in the message. It never takes a colour or style from it.

## 7. When something goes wrong

| What happens | What you see |
|---|---|
| **The company theme can't be read** | The default look, as today |
| **Your settings can't be read** | The last ones this device knew |
| **Admin removes a colour that an app uses** | The app shows the company colour. The agent gets a warning at the next publish |
| **Admin turns off own themes** | You see the company look. Yours is kept, not deleted |
| **A company font was deleted** | VAM refuses to delete a font in use, as today |
| **An older VAM** | It refuses the new fields, and the Look screen says to update VAM. Light and dark work, kept on the device. It ignores an app's colour line |
| **An older Squrell App** | Company colour and font show. No dark |
| **Two admins save at once** | The last one wins, as today |

The brainstorm page said an older VAM would refuse an app with a colour line. The code shows it ignores the line, which is better.

## 8. What it changes in existing designs

| Existing rule | |
|---|---|
| Theme routes, fonts and logo | **Extends** |
| The locked company colour | **Changes less than you approved.** The lock stays for documents, slides and HTML pages. Only apps may pick a listed colour |
| The new bridge message | **Extends.** Question 1 |
| A theme change redraws an open page at once (PP-R22) | **Deviates.** Question 2 |
| The light and dark menu in the Squrell App | **Builds on.** It gets spacing and high contrast |
| Components (AL2) | **Builds on.** The new pieces read the named colours for links, charts, shadows and menus from the start |

## 9. Questions, all answered yes

1. **Your choice: may the approved message also carry spacing and high contrast?** You approved it for light and dark. Without this, changing either one would redraw the open app and lose a half-filled form. Recommended: **yes**.
2. **Your choice: when the company look or your own theme changes, may an open app keep the old one until you open it again?** Today it redraws at once, and typed text is lost. Widgets would still change right away. Recommended: **yes**.
3. **Are eight fixed colours for apps enough at first?** A company's own second colour, such as "our orange", would come later. Recommended: **yes**.

## 10. Phases

| | Phase | Outcome | Size | Depends on |
|---|---|---|---|---|
| **AL6** | Light and dark | Apps, cards and widgets follow light and dark. Spacing and high contrast in the menu, kept on the device | M | AL2 |
| **AL7** | Company look | Five looks, and the **Look** screen in Organization settings with a preview on one of the admin's own apps | M | AL6 |
| **AL8** | App colour | "Make this app teal" works, and the agents' guide explains it | S | AL7 |
| **AL9** | Your settings | They follow you from web to Mac. Your own theme, if the admin allows it | S | AL7 |

AL8 and AL9 can be built at the same time. AL6 can be built beside AL3.

**The Look screen:** pick a look, a colour, a logo and a font (ready, or your own file). See it in light and dark. Save, or go back to the default.

**Later, tracked:** a company's own colours for apps, a second logo for dark, the full editor, and setting the theme by asking your assistant.

**Checked by hand before the release:** the switch to dark in the Mac app and on a real phone.

## 11. Next

The spec for AL6, once AL2 is specified.
