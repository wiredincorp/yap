# ADR 0003: The user's own mixes

Status: accepted (roadmap F7). Date: 2026-12-11.

## Context

[ADR 0002](0002-monitor-and-stream-mix.md) gave yap two mixes: the **stream**
(the main output) and the **monitor**. Roadmap F7 asks for more, such as a
chat without the music and a recording with everything, each sent to one or
more devices. yap's own driver (M6) is not signed yet, so each mix needs a
virtual cable of its own.

## Decision

### Four slots besides the stream and the monitor

A mix has a level for the mic and one for each channel, 0 to 1, after the
channel's own level and mute. The bus has `MAX_MIXES` (4) slots, so every
level has a fixed place: an `AtomicU32` per slot on each channel and on the
bus for the mic. As in ADR 0002, the control side stores a level and the audio
thread loads it once per piece and ramps to it. Nothing is swapped, allocated
or freed on the audio thread when a fader moves.

ADR 0002 expected a matrix through the command ring past two or three mixes.
Fixed slots turned out simpler: four levels per channel cost 16 bytes, and a
level still needs no snapshot with the others.

A mix is made only while an output plays it (`Seat::mix_all` takes a bit per
slot), into a buffer made with the player. It starts from the whole mic chain,
as the stream does; the fast monitor's earlier copy is the monitor's alone.

### Outputs like the monitor's

Each output is a shared-mode render stream with its own ring and pacing, fed
from the capture thread (`Passthrough::attach_mix_output`). At most 4 outputs
per mix and 8 in all. The capture thread keeps them in a list allocated before
the stream starts; what is replaced goes back through the retired ring. An
output that fails is retried every 2 seconds and never touches the stream or
the monitor. Mixes play only while the mic path runs: that thread makes them.

### One cable, one mix

Windows adds together everything played to a device, so two mixes on one cable
would become one. The engine refuses a device that another mix has, and does
not play a mix on the main output or the monitor; the output then says why.

### yap's mute and output gain reach every mix

A mix's cable is a microphone to some other app. **Mute** and push to talk
must therefore silence every mix, not only the stream: `set_muted` applies to
the mixes' outputs in the same call, and a new output is silent until it has
taken yap's mute. The output gain applies to them as it does to the stream and
the monitor. Each mix also has a mute of its own.

### Persistence and protocol

`channels.json` (still version 1) gets an optional `mixes` list: `id`, `name`,
`muted`, `mic`, `levels` by channel ID, and `outputs` (`deviceId`,
`deviceName`). It is left out while there are no mixes, so existing files keep
their meaning. A file edited by hand is made safe on load: levels clamped, and
a device kept only by the first mix that names it.

Capability `mixes.user.v1`: channel results gain `mixes`, with `running`,
`error`, `latencyMs` and `recordingId` for each output; `mixes.add {name}`,
`mixes.remove {id}` and `mixes.set {id, name?, muted?, mic?, levels?, outputs?}`.

## Defaults

- No mixes until the user adds one.
- A new mix has the mic at 100% and nothing else, and no output: no sound
  reaches another app until the user raises a level and picks a device.

## Consequences

- Each playing mix costs one copy, and one multiply-add per sample for each
  channel that sounds. Each output costs a render thread and a resampler.
- A recording that should go on while the stream is muted is not possible: the
  mute is for every output. Muting a single mix is.
- With M6, yap's driver could offer a microphone per mix in place of a cable.
