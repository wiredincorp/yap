# ADR 0002: Monitor and stream mixes

Status: accepted (roadmap F5). Date: 2026-12-11.

## Context

yap has two outputs fed from one capture thread:

- the **stream**: the main output, usually a virtual cable that other apps
  use as a microphone;
- the **monitor**: the user's headphones, "what you hear".

Roadmap F5 asks for a separate mix for each: what you hear and what the stream
hears, with a level for the mic and for each channel in each mix. Before this,
[ADR 0001](0001-mixer-channels.md) (F6, channels) fixed the routing with one
flag per channel, `monitored`:

| Channel | Stream | Monitor |
|---|---|---|
| Mic chain | yes | yes |
| Soundboard | yes | yes |
| App groups | yes | no |
| Second input | yes | yes |

The mixer worked a piece at a time (one chain block, `MAX_BLOCK_FRAMES`): it
added the monitored channels into the processed mic, handed that to the
monitor tap, then added the others. With the fast monitor (roadmap L3) the
monitor heard an earlier copy of the mic (`early`), with the same monitored
channels added.

The roadmap asks for a design note first, because the mixes have to change
inside the audio thread without allocating. The capture callback must not
allocate, lock, log, do I/O or block (CONTRIBUTING.md).

An earlier F5 attempt, written before F6 merged, kept three fixed sources (mic,
apps, soundboard) with six levels on the bus. F6 replaced those sources with
channels that come and go, so the levels now belong to the channels.

## Decision

### Two levels per channel, and two for the mic

Each channel keeps its **level** and **mute** from F6: they act on the
channel before either mix (its chain, then its level, then its meter). Each
channel gains two **mix levels**, linear 0 to 1:

- `stream`: how much of the channel the stream hears;
- `monitor`: how much of it you hear.

The mic, which is not a channel on the bus, has the same two levels. They act
on the processed mic (or, with the fast monitor, on the earlier copy the
monitor hears). The output's own gain and mute, and the monitor's volume,
still apply after the mix, as before.

So with `c` the channels' buffers after their chain and level:

```
stream  = mic      · mic.stream  + Σ c · c.stream
monitor = mic_heard · mic.monitor + Σ c · c.monitor
```

### The swap: atomics, ramped, into buffers made in advance

**Nothing about a mix is a structure that has to be swapped.** Which channels
exist already moves through the rings of ADR 0001 (`AddChannel`,
`RemoveChannel`, boxed and handed back to be freed on the control side). A
mix is only a pair of numbers per channel, so:

- Each channel's two mix levels live in its shared controls, next to its
  level and mute, as `AtomicU32`s holding `f32` bits. The mic's two live on
  the `Bus`. The control side stores them; the audio thread loads them with
  relaxed ordering once per piece. A store of one word is the whole swap:
  there is no pointer to exchange, nothing for the audio thread to free, and
  no ring to fill when a slider moves.
- A channel made on the control side starts with its mix levels already set
  (`Bus::add_channel(key, levels)`), so it is never heard in the wrong mix,
  even for one piece.
- **Levels ramp across each piece.** The audio thread remembers the levels it
  used at the end of the last piece (on the channel, and for the mic on the
  player) and moves each one linearly to its new value over the next piece,
  so a fader never clicks. A level that is and stays 0 costs nothing; one
  that is and stays 1 is a plain add, so the default mix is bit-for-bit what
  the fixed routing produced.
- **The monitor mix has a buffer of its own**, one piece long, allocated with
  the player when the bus is made, on the control side. Per piece the audio
  thread renders the channels (as in ADR 0001), writes the monitor mix into
  that buffer from the mic (or its early copy) and the channels, hands it to
  the monitor tap, then mixes the stream in place over the processed block.
  Blocks longer than a piece are worked through in pieces, so no block length
  makes the thread allocate.

Two levels are read as two loads, so a piece may see one new level and one
old one. That is inaudible: each level ramps, and the next piece, a few
milliseconds later, has both.

### Defaults keep today's routing

A channel's mix levels default by kind: `stream` is 1 for all; `monitor` is 1
for the soundboard and the second input and 0 for app groups. The mic's are 1
and 1. That is the table above, so existing setups sound exactly as before.

### Persistence

`channels.json` (still version 1) gets optional `stream` and `monitor` fields
on each strip, and a `mic` object (`{stream, monitor}`). A missing field means
"the default for this kind", so files written before F5 load with today's
routing, and a file written by F5 that an older yap reads simply loses the
extra fields (serde ignores unknown fields there).

### Protocol

Capability `mixes.v1`:

- `channels.list` and every channel result gain `mic: {stream, monitor}`, and
  each channel gains `stream` and `monitor`. `monitored` stays, as
  `monitor > 0`, for older apps.
- `channels.set` takes `stream` and `monitor` (0 to 1), and the ID `mic`,
  which takes only those two.

### What it costs

Per piece the audio thread does at most one multiply-add per sample per
sounding channel per mix, plus one copy for the monitor's mic. Each player
keeps one more stereo piece (`MAX_BLOCK_FRAMES` frames) for the monitor mix.

## Alternatives considered

- **A boxed mix matrix swapped through the command ring**, like chain edits:
  the control side builds a new matrix, the audio thread takes it and hands
  the old one back. It would give a consistent snapshot of every level, which
  nothing needs, at the cost of a ring entry per slider step and a box to
  free for each. Levels change far more often than the set of channels.
- **A triple buffer of the whole mix.** Same snapshot, no ring; still more
  machinery than independent levels need.
- **Keeping one flag and adding a second tap.** Tapping before and after some
  channels cannot give independent levels, and taking a channel out of a mix
  by subtracting it is not exact once the chain or a limiter runs.
- **Replacing the channel level with the two mix levels.** It would drop a
  control, but the soundboard's level is the soundboard volume users already
  have (`sounds.volume`), and the meter reads after it; keeping it keeps
  existing settings' meaning.

## Consequences

- Music can go to the stream without echoing in the headphones (the default
  for app groups), or into the headphones without reaching the stream; a
  soundboard can be previewed in the monitor only.
- Raising an app group's monitor level played those apps twice in the
  headphones: once from the app, once from yap a little later. Since the
  release after 1.8.6 yap holds its own copy back wherever the app is heard
  already (below). Taking an app off the speakers is F8.
- Turning the mic's stream level down takes the voice out of the stream while
  the channels stay in it.
- While another path holds the bus's player (only for an instant during a
  restart), a path mixes nothing and the mic's levels are not applied, as
  before.
- F7 (more mixes) would add a level per channel and a buffer per mix; past
  two or three mixes a matrix through the ring may be worth it. (Built with a
  fixed slot per mix instead: [ADR 0003](0003-user-mixes.md).)

## Addendum: every app is heard once (2026-12-23)

Process loopback records an app without silencing it, so a mix that plays on
the app's own device repeats it about 100 ms later. The engine works out what
would be heard twice (`once.rs`) and holds it back:

- **direct**: the app plays on a device the mix is heard on. For the monitor
  that is its device and, with headphone effects, both ends of their path;
- **inside**: another shared app started this one, so its recording has this
  one's sound too (Discord and its helper), and both are up in the same mix;
- **loop**: yap was started by the app, whose recording then has yap in it.

A held level is given to the audio thread as 0, through the atomics above, so
nothing changes there and the mic's path has no added delay. The saved level
stays, and channels report `held` (`monitor`, `stream`, `mixes`).

Where apps play comes from Windows' audio sessions: about 8 ms on a worker
thread, every 1.5 s, and only while a shared app is up in a mix. It is also
looked up before an app is first shared or raised, and at once when a device
changes. A newly shared app waits outside the monitor until then.

Known limits: an app moved to another output while it plays can double until
the next look. An app that *records* a device's loopback is listed by Windows
as playing on it, and nothing tells the two apart (some drivers meter the
whole device for each session), so its copy is held there too.
