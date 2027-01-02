# yap for AI agents: `yap-mcp`

An optional program that lets an AI agent you already use look at yap, measure
a recording of your voice, suggest effects, and put them in place once you say
yes. It speaks the [Model Context Protocol](https://modelcontextprotocol.io)
(MCP) over standard input and output.

It brings no AI of its own and needs no key. It opens no port unless you start
[`serve`](#your-own-address), and connects to nothing unless you let
[web apps](#chatgpt-claude-and-muse-on-the-web) in. yap works the same without it.

**State:** built and tested on a branch, not in a release.

## Set it up

Open **Settings › Appearance › Features › Use yap in another app**, or press Ctrl+K and
type "MCP". If yap-mcp isn't there yet, **Add it and restart yap** installs it. Ticking
**Let AI apps help with your sound** in yap's setup does the same. (From source:
`cargo build --release -p yap-mcp`.) Then:

1. **App:** pick the one you use.
2. **Access:** whether it asks before changes, only looks, or changes things by
   itself. This sets the rule for *edit* [below](#what-it-may-do), for every app.
3. **Connect:** opens the app's own page or gives you what to paste.

yap finds `yap-mcp.exe` next to `yap.exe` or in
`%LOCALAPPDATA%\Programs\yap-mcp`. In a terminal the same is:

```
yap-mcp setup claude-code      # or claude-desktop, codex, cursor, vscode, other
yap-mcp check                  # does it reach yap, and what is allowed?
```

It only prints. No other program's settings are touched. For example:

| Client | What it prints |
|---|---|
| Claude Code | `claude mcp add --scope user yap -- "C:\...\yap-mcp.exe"` |
| Codex | `[mcp_servers.yap]` for `config.toml`, with a 120 s limit so there is time to answer a question |
| Claude, Cursor, VS Code, others | the JSON for their file, and where that file is |

Then ask for something like *"Listen to my recording and make me sound like a
polished rap vocal, not too much."*

## ChatGPT, Claude and Muse on the web

A web app can't start a program on your PC, so it needs an address. There is one for
everybody, `https://mcp.yap.rip/mcp`: press **Turn on and get a code** in yap and type the
code when the app asks. [MCP-RELAY.md](MCP-RELAY.md) says how that works, what passes
through it and **what is not online yet**.

### Your own address

Without yap's relay in between:

```
yap-mcp serve https://mcp.example.com     # answers on 127.0.0.1:7431 only
yap-mcp web-apps                          # who is connected
yap-mcp web-apps forget                   # signs all of them out, at once
```

Something else has to lead that address to this PC. For example, a Tailscale
Funnel on a port of its own, with a rewrite from your domain to it:

```
tailscale funnel --bg --https=8443 http://127.0.0.1:7431
```

Then add `https://mcp.example.com/mcp` as a connector. ChatGPT calls this
developer mode. Claude has it under Settings > Connectors.

- To connect, the web page shows a number and you pick it in a window on the
  PC. No password. Only the sign-in addresses of ChatGPT, Claude
  and Muse are accepted, at most five tries in ten minutes. Muse's are
  not in Meta's documentation: other servers saw one, and it leads on to the
  other. Signing in from Muse was not tried yet.
- Each web app has its own proposals, undo and 30-minute permission.
- Sensitive tools are never offered to a web app, whatever the rules say.
- Everything else is as above: windows to pick a recording, to listen and to
  allow a change open on the PC, not in the browser.
- The numbers, and a spectrogram if asked for, go to that web app's company,
  through the tunnel and the domain's host. The audio stays here.
- It works while the PC is on and `yap-mcp serve` runs, or with yap's relay while yap is
  open.

Signing in is OAuth 2.1 with PKCE, in [remote.rs](../engine/mcp/src/remote.rs).
Access lasts an hour and is renewed for up to 30 days without use. `remote.json`
keeps hashes, not tokens.

## What happens then

1. You pick a dry recording in a file window, or add one with
   `yap-mcp add-recording voice.wav`. The agent gets an ID, never a path.
2. `analyze_recording` measures it here. The agent gets numbers and, if it
   asks, a spectrogram. It never gets the audio.
3. `suggest_chain` makes a starting point by fixed rules, or the agent puts
   its own together with `propose_chain`.
4. `preview_chain` plays the recording through it away from your microphone
   and compares before and after at equal loudness.
5. `listen_to_preview` lets you hear both.
6. `apply_chain` asks you in a window the agent can't answer, then swaps the
   whole chain at once.
7. `undo` takes it back. It works for almost everything an agent changes, one
   step after the other; what can't be undone says so. If you changed the same
   thing since, it asks first.

A reference recording can steer the broad tone. It can't reveal which effects
an artist used, and `yap-mcp` tells agents so.

## What it may do

Four kinds of tools. `yap-mcp permissions` shows and changes the rules, per
kind or per tool.

| Kind | Examples | At first |
|---|---|---|
| Read | chain, plugins, measurements, history | allowed |
| Preview | file window, offline preview, listening | allowed |
| Edit | apply, presets, gain, mute, mixer, soundboard, looks | asks you |
| Sensitive | unmute, share an app, change devices, start audio, headphones, hotkeys, play a sound, file windows, delete | off |

- The question names the program and lists what would change. You can allow it
  once or for 30 minutes in that session. Enter and Esc both mean no.
- Sensitive tools ask every time, even when set to `allow`.
- Tools that are off aren't offered to the agent.
- `yap-mcp pause` stops every agent at once, connected ones too.
- A permissions file that can't be read allows nothing.
- Everything changed or refused is in `history.jsonl` and `get_history`.

There is no tool that runs a command, opens a file by its path, downloads,
installs a plugin, takes plugin state, or passes a raw request to the engine.
A test checks every tool's arguments for that.

**What this does not protect against:** another program running as you can
edit the permissions file or talk to yap's engine directly, as it already can
today. The rules bind agents that go through MCP.

## How it is built

```
AI agent ──stdio, MCP──> yap-mcp ──named pipe──> yap-engine ──> audio threads
                          │   │                     ^
                          │   └─ plugin preview      └── yap's window, same pipe
                          └─ yap-voice: measure, suggest, render
```

- `engine/voice` (`yap-voice`) measures, suggests and renders. It knows
  nothing of MCP. "Tune my voice" in yap's window uses it too.
- `engine/mcp` (`yap-mcp`) has the tools, rules, proposals and undo. It uses
  the same pipe and requests as yap's window. The engine has nothing for it alone.
- `ui-gpui/src/requests.rs` is what yap's window can be asked for. It goes
  through the same steps as a click.
- Nothing here runs on an audio thread. The engine prepares a chain beside the
  audio and swaps it in with its usual short crossfade.
- Every chain has a revision. If you turn a knob after a proposal was made,
  applying it is refused.
- A new plugin goes in switched off, gets its parameters, is read back, and is
  then switched on. If any step fails, the old chain comes back. The chain
  from before is also saved as the preset "Before last AI change".
- Previews load plugins in a process of their own, with a 60 s limit. A crash
  there reaches neither yap nor `yap-mcp`.
- Effects on a channel or the headphones have no preview on your voice. They are
  built-in ones only, end in a limiter, and are refused if a made-up voice gets
  more than 6 LU louder or above -8 LUFS.
- A chain from an agent always ends in a limiter. A result over 0 dBTP or
  louder than -8 LUFS can't be applied.

Clients on the 2026-07-28 protocol and older ones that begin with `initialize`
both work. `yap://chain` and `yap://jobs` can be subscribed to.

### Limits

- Parameters of a plugin that is already playing are set one after the other,
  just before the chain changes.
- The engine has no compare-and-swap. Between the last revision check and the
  change there are a few milliseconds in which a knob turned in yap would be
  overwritten.
- A plugin preview copies parameters. What a plugin keeps outside of them is
  missing from the preview, and it says so.
- Setting up a new plugin holds the old and new chain at once: 16 effects at
  most for both.
- Recordings are WAV, up to ten minutes. Previews are up to 30 seconds.

## From yap to an agent

```
Yap ──> analysis ──> authorized event ──> agent ──> proposed chain ──> Yap preview ──> Apply
```

`yap-mcp send-analysis voice.wav polishedRap` measures a recording and leaves
an analysis with an ID made from its contents. It holds the numbers, the goal,
the chain's revision and your plugins' IDs: no audio, picture, path or file
name. Agents read it with `get_job`.

In yap's window, **Tune my voice** has **Send to my AI app** when `yap-mcp` is
installed. That sends the measurements, the goal and the chain yap suggested,
and no sound. There is no recording behind it for the agent to preview with, so
it tries its ideas on one you give it or on the made-up voice.

With `--to chatgpt`, `--to claude` or `--to muse` it is for that web app: the others
can't read it, and the one it is for can be told.

How an agent hears of it:

| Way | State |
|---|---|
| **It asks.** `get_status` names analyses this agent has not read, from the last week; `list_jobs` marks them `new` | for every client; tested with a test client |
| A connected client subscribed to `yap://jobs` | works, tested |
| Copy the numbers (`yap-mcp copy-analysis`) into any chat | works |
| [ChatGPT MCP Events](https://developers.openai.com/plugins/build/mcp-events.md): `analysis.completed` | works over `serve --events` with a receiver made for the test; **not tried with ChatGPT** |

A subscription tells the *client* something changed. Whether that wakes a chat
is up to the client, and most don't. So say "I sent you something from yap", or
paste the message yap offers after sending.

[ACCEPTANCE.md](mcp/ACCEPTANCE.md) is the plan for trying this with a real
ChatGPT, Claude or Muse. It has not been run.

### Events for web apps

```
yap-mcp serve https://mcp.example.com --events
yap-mcp send-analysis voice.wav polishedRap --to chatgpt
```

Off without `--events`. Then a web app that is signed in can call
`events/list`, `events/subscribe` and `events/unsubscribe` at `/mcp`.

- **You agree first**, in a window that shows where the messages would go. At
  most five such questions in ten minutes. Renewing the same one isn't asked
  again.
- **Only what you send to it goes out.** Without `--to`, nobody on the web is
  told. No recording, sound or live value ever starts a message.
- Each analysis has one chance, with four attempts. If `serve` isn't running,
  is paused, or nobody subscribed, it isn't sent later. It can still be read.
- Before anything else the receiver has to answer a signed challenge. Every
  message is signed (Standard Webhooks) and goes over HTTPS to an address that
  was checked right before. This PC and private networks are refused,
  redirects aren't followed, and the certificate must fit the name.
- `yap-mcp pause` and `web-apps forget` stop it, between two attempts too.
- `history.jsonl` has every question and message, without secrets.

Limits: subscriptions are kept in memory, so they end when `serve` does, and
after a day unless renewed. OpenAI asks for ones that last; that needs secrets
on disk, and is left until this was tried with ChatGPT. There is no replay.

## What it covers

[coverage.json](mcp/coverage.json) lists everything yap does, with its engine
requests and menu actions, and whether an agent can do it. A test fails when
yap gets something new that isn't in it, or it claims a tool there isn't.

Of 53 capabilities: 36 have tools, 6 in part, 2 have none yet, 9 are left out on purpose.

| Area | Has a tool | In part | Not yet | Left out on purpose |
|---|---|---|---|---|
| Status | see whether yap runs and what its audio does; diagnostics report; what agents did; live level meters |  |  |  |
| Microphone chain | see effects, order and settings; add, remove, move, copy, reset, switch or change effects; take a change back; bypass all effects; starter and vocal chains; automatic EQ from pasted or public profiles | EQ, Tune and delay displays |  |  |
| Voice analysis | measure a recording; let the user pick or delete a recording; hear before and after | analyses the user sends to an agent | record a sample through yap | "Tune my voice", which only the user starts |
| Plugins | find installed plugins; read and set a plugin's parameters; resume a plugin yap stopped after a crash | favourites, hidden plugins and extra folders |  | plugin windows; install or download plugins |
| Presets | list, look into, save, load and delete; rename and duplicate | import and export files |  |  |
| Devices | see devices and audio settings; choose microphone, output and monitor; start and stop the microphone path; gain, mute and monitoring; buffers, exclusive mode, delay presets and inputs; see virtual cables | ASIO driver |  | virtual cable |
| Mixer | see channels and mixes; channel faders, mute and name; effects on a channel; groups and mixes; how the mixer looks |  |  | watch one channel's spectrum |
| Apps | see apps, share them and set how loud yap takes them |  |  | where an app plays, and hiding apps |
| Headphones | headphone effects and what plays through them |  | find a headphone preset in AutoEq's list |  |
| Soundboard | stop all sounds; list pads, play one, volume | import, trim, rename, colour, picture, sort and delete pads |  | get a sound from a web page |
| Hotkeys | set hotkeys |  |  |  |
| App | pages, tabs and settings; themes |  |  | theme store, plugin and preset marketplace; updates, quitting, links, clipboard and files in Explorer |

"Has a tool" doesn't mean tried on real devices. The notes in the file say
what a test did reach.

Some of it needs yap's window to be open: the soundboard, hotkeys, looks,
pages, themes, starters and plugin favourites belong to it. It takes a fixed
list of requests on a pipe of its own that only you and Windows can open. Each
names what it was based on, is checked as a whole, and is refused if the same
part changed meanwhile.

## Speed

Measured on the development PC with release builds and a 12 s made-up voice.
Offline work, not delay added to your microphone.

| Call | Time |
|---|---|
| `get_chain` | 1 ms (median) |
| `list_effects` | 1.5 ms (median) |
| `get_status` | 9 ms (median) |
| `analyze_recording` | 81 ms (median), 0.5 s with a spectrogram |
| `suggest_chain` | 0.7 s |
| `preview_chain` | 0.8 s with pictures, 0.7 s with the test plugin |
| `apply_chain` | 7 ms, 0.2 s with the test plugin |
| `undo` | 8 ms |

`yap-mcp` used 26 MB of memory. These were measured with 35 tools; now there
are 79.

`preview_chain` gives the delay a proposal would add and the processor time it
took. Suggestions add no delay unless you allow it.

## What was tested, and how

| | |
|---|---|
| Real | `yap-mcp.exe` over stdio with both handshakes, against a separate `yap-engine.exe` on its own pipe with settings in memory. Chain, presets, mixer and gain changes and undo are read back from the engine past `yap-mcp`. |
| Real plugin, but ours | A VST3 test plugin built from this repository: parameters set, read back and undone; a crash during preview. |
| yap's window | A real `yap.exe`, unseen, with its own pipes and folders: soundboard, hotkeys, looks, themes, pages, favourites and starters, each undone, and a change based on an old state refused. |
| Over real HTTP | `serve` against a separate engine: signing in, a wrong number, a stolen code, renewal, tools, apply, undo and signing out. |
| Over real HTTPS | Events from the subscription to the signed message, with the real `send-analysis`: a no, another app, retries, a redirect, silence, a wrong and an untrusted certificate, a name that moves into the home network, pause and signing out. The receiver is on this PC; a stand-in leads its name there. |
| Made up | All voices and sounds. The user's answers in tests. The receiver of events. |
| Not tested | The question, file and listening windows by hand. Changing real devices or starting audio, so also live levels, playing a sound, mixes and headphones by ear. Hotkeys pressed in Windows. Resuming a crashed plugin. Commercial plugins. Signing in from ChatGPT, Claude or Muse, and their events. The setup text inside each client. |

Run them with `cargo test -p yap-mcp -p yap-voice`, and those with yap's window
with `cargo test -p yap-mcp --test window -- --ignored`. They never reach a yap
that is running.

## What comes next

1. The stages in [ACCEPTANCE.md](mcp/ACCEPTANCE.md).
2. Settings > Agents: permissions, pause, history.
3. Subscriptions that outlive `serve`, once events work with ChatGPT itself.
