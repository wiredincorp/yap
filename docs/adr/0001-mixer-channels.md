# ADR 0001: Mixer channels

Status: accepted (roadmap F6). Date: 2026-12-10. The fixed routing below is
superseded by [ADR 0002](0002-monitor-and-stream-mix.md) (F5): a level per
channel in each mix, whose defaults are this routing.

## Context

Roadmap F6 asks for **channels**: app groups, the soundboard and a second
input, each with a level, a mute, a meter and optionally its own chain. The
roadmap says F6 grows from F5 (separate monitor and stream mixes) and that this
work starts with a design note, because the mixer must change inside the audio
thread without allocating.

F5 is not on `main` yet. Before this change the mix bus in
`micchain-core/src/mix.rs` had one flat list of voices (soundboard clips) and
sources (captured apps), all added into the mic after the chain, with one
volume for the soundboard and one gain per app.

## Decision

### Channel model

A **channel** is a slot on the mix bus with:

- a key (`u64`); the soundboard is `1`, the default app group is `2`, the
  second input is `3`, and other app groups are a hash of their id with the top
  bit set, so they cannot collide with the fixed keys;
- shared controls the control side changes with atomics and the audio thread
  reads: level (gain bits), mute, and a peak meter the control side takes;
- a stereo work buffer of one chain block (`MAX_BLOCK_FRAMES`), allocated when
  the channel is made, never on the audio thread;
- an optional chain (`ChainProcessor`), built for one sample rate;
- whether it is **monitored**: heard in the monitor as well as sent to the
  stream.

The bus holds at most 16 channels (`MAX_CHANNELS`): the soundboard, the second
input and up to 14 app groups (`MAX_GROUPS`, which counts the default group).

Since 1.6 a group holds one app: the engine gives every shared app its own
(`app_strips.rs`) and splits groups from older settings, each app keeping the
levels and effects its group had. The default group takes the apps there is no
room for.

Voices always play into the soundboard channel. Each captured source names the
channel it plays into; a source whose channel has gone plays into the default
app group.

### Routing

Until F5 lands, routing is fixed and keeps today's behaviour:

| Channel | Stream (virtual mic) | Monitor |
|---|---|---|
| Mic chain | yes | yes |
| Soundboard | yes | yes |
| App groups | yes | no |
| Second input | yes | yes |

The mixer works a block at a time: it mixes monitored channels into the
signal, hands that to the monitor tap, then adds the stream-only channels. This
is the same split the code made before (clips heard, apps not), extended to the
new channels. F5 turns the "monitored" flag into a level per mix.

### Real-time handover

The control side never touches a channel the audio thread owns. Everything
moves through the existing single-producer, single-consumer rings:

- `AddChannel(Box<Channel>)`: the control side builds the whole channel
  (buffer and controls) and moves the box in.
- `RemoveChannel(key)`: the audio thread unhooks it and sends the box back on
  the retire ring, where the control side frees it.
- `Chain(key, ChainMessage)`: either a new boxed `ChainProcessor` built for a
  rate, or an update (a prepared chain) for the processor already there. An
  update is applied with the chain's own crossfade (`can_update`/`apply`). If
  the processor is mid-fade, the update waits on the channel in the box it
  arrived in (`pending`), and any update it replaces is retired, so the audio
  thread never drops a box it would have to free.
- Removed processors and replaced updates go back as `Retired::Processor` and
  `Retired::Update`. The control side drains the retire ring whenever it sends
  a command.

A chain runs only when it was built for the current rate (`chain_rate`).
After a rate change the channel plays dry until the control side resends the
chain at the new rate (`refresh_chains`, at most 1.5 s later, on the engine's
reconcile tick). A chain also stops running once its channel has been silent
for a second (`TAIL_MS`), so idle channels cost nothing.

Nothing on the audio thread allocates, locks, logs or waits. The tests in
`mix.rs` cover levels, mutes, meters, chains and rate changes, groups coming
and going, and blocks longer than one chain block.

### Second input

The second input uses the same capture code as app audio (`apps.rs`), opened
on a capture device instead of a process loopback. It is WASAPI shared mode
with `AUTOCONVERTPCM`, so Windows converts its format and rate to stereo at
the mix rate. ASIO is not used for it: the mic may already hold the ASIO
driver, and one driver can be opened once. Its source ring keeps a cushion of
**Quick** 15 ms, **Balanced** 25 ms or **Steady** 40 ms (default); a smaller
cushion is less delay and more risk of clicks when the two clocks drift. The
ring's ceiling is four times the cushion.

### Chains

Channel chains take built-in effects only. Plugins stay on the mic chain,
where they are vetted, sandboxed and their latency is shown. Noise suppression
is allowed on the second input only; on clips and app audio it would remove
music. The engine rejects other chains (`check_chain`), and resets a saved
chain that fails the check.

### Persistence

Channels are saved in `channels.json` next to the other settings (version 1).
A missing file gives the defaults: every channel at 100 %, unmuted, no chain,
second input off. The soundboard's level is the existing soundboard volume,
so `sounds.volume` and the soundboard channel's level are the same value, and
existing settings keep their meaning. An app's group is saved with its app
route (`group`, absent = the default group), so old routes stay in the
default group.

### Protocol

Capability `channels.v1`:

| Request | Parameters | Result |
|---|---|---|
| `channels.list` | none | `{channels, running}` |
| `channels.levels` | none | `{levels: {id: peak}}`, the peak since the last call |
| `channels.set` | `{id, name?, level?, muted?, chain?, enabled?, deviceId?, deviceName?, buffer?}` | `{channels, running}` |
| `channels.addGroup` | `{name}` | `{channels, running, id}` |
| `channels.removeGroup` | `{id}` | `{channels, running}`; its apps move to the default group |

`apps.set` takes an optional `group`.

## Consequences

- Channels work today with the routing users already have, and F5 replaces
  one flag with per-mix levels instead of rewriting the bus.
- A channel chain can be silent for up to 1.5 s after a rate change. This is
  rare (a device switch) and avoids building chains on the audio thread.
- The second input adds its cushion to its own delay, not to the mic's.
- The headphone chain is unchanged in the engine; the app now calls it
  "effects on what you hear".
