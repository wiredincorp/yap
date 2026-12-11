# Noise suppression

The **Noise suppression** effect removes steady background noise (fans, hum,
air conditioning, computer whine) from the mic chain. It adds no delay: the
voice comes out at the same moment it went in.

It runs on the mic chain only. The headphone chain doesn't offer it, and an
older engine without the `chain.noiseSuppression.v1` capability isn't offered
it either.

Ctrl+K › *Turn noise suppression off* switches off every suppressor in the
mic chain. When any is off, Ctrl+K offers *Turn noise suppression on*, which
switches them all back on, or adds one at full strength when the chain has
none. It applies the same way as flipping the effect's own switch.
## Where Add effect puts it

Other effects are added at the end of the chain. Noise suppression goes where
it works best, and yap says where it went:

- Right after the high-pass, so the rumble is gone first.
- Before the gate, compressor and limiter. They react to level: a compressor
  in front would raise the noise between words, and a gate would chop up the
  noise the effect listens to.
- With no high-pass, it goes before the first gate, compressor or limiter.
  With none of those either, it goes at the end. Plugins don't count either
  way, since yap can't tell what they do.

This only chooses where a new effect lands. Effects already in the chain
don't move, and you can move noise suppression anywhere afterwards.

## How it works without delay

RNNoise, the usual open-source suppressor, works on 10 ms frames with a 10 ms
look-ahead, so running it inline adds about 20 ms. yap instead runs it as a
sidechain: the effect only measures, and a filter that follows its
measurements does the cutting.

1. A copy of the input is resampled to 48 kHz for analysis. The audio itself
   stays at the device rate.
2. RNNoise (`src/denoise/rnnoise/`, a port of nnnoiseless 0.5.2) reads each
   10 ms of the copy and estimates a gain for each of 22 bands.
3. The gains become a minimum-phase FIR filter (256 taps at 48 kHz, designed
   through the real cepstrum). A minimum-phase filter puts its energy at the
   start, so it adds well under a millisecond of delay, unlike a linear-phase
   one. Filters crossfade over 2.5 ms, so changes don't click.
4. The filter runs on the live audio, sample by sample.

RNNoise's gains trail a word's start by 20–30 ms, so on its own this would clip
the first syllable of each word. A fast path watches the input every 2.5 ms
through a 5 ms window. When at least three speech bands rise well above the
noise measured in quiet moments, those bands open at once. RNNoise takes over
once it catches up.

## Inline mode

The effect's **Mode** chooses between **No delay** (the default) and **More
removal · +20 ms**, which runs RNNoise inline. The setting is saved as
`"inline": true` on the effect; chains and presets without it keep no delay.

Inline mode holds the voice back 20 ms (plus a few samples of the analysis
resampler at rates above 48 kHz), so each RNNoise frame's gains reach the
audio they were measured on. The filter then moves from one frame's gains to
the next over 10 ms, while the audio between those frames' window centres
goes through, as RNNoise's overlap-add does. The fast path isn't needed and
is off, so it can't open bands on a swing of the noise.

In `tests` (`inline_mode_removes_more_around_words_and_keeps_word_starts`,
a synthetic voice in 300 ms words over fan noise), inline mode removes
13.5 dB in the gaps between words where no delay removes 10.9 dB; most of the
difference is in the first 25 ms after each word. Word starts lose 0.1 dB
instead of 1.4 dB. Steady noise is turned down the same in both modes.

The delay counts in the reported latency: the engine sends it as
`audio.state.effectLatencySamples` at the running rate, and the footer, the
Routing page and the chain header add it to the total and name it. The delay
is in everything yap sends, including your monitor, so inline mode suits
people who don't listen to themselves. Switching modes crossfades the chain,
like adding a plugin, and the suppressor keeps running.

## Voice-aware gate

RNNoise also scores each 10 ms frame for how likely it is to be a voice. A
gate set to open for **Voice only** (`voiceAware` in the chain) reads that
score, so a cough, a keyboard or a door doesn't open it:

- The gate opens only when the level passes its threshold **and** a frame
  in the last 200 ms scored 0.8 or more. The 200 ms bridge the dips between
  words, so only the first word after a pause waits for the score.
- With noise suppression switched on earlier in the chain, the gate reads
  that suppressor's score, which costs nothing more. Without it, the gate
  runs its own copy of RNNoise's analysis (the network only, without the
  filter): about 0.5% of one core at 48 kHz (44 µs per 10 ms in
  `dsp_bench`). Its description
  says which it uses.
- It adds no delay. The cost is that RNNoise needs its 10 ms frame and about
  one more to be sure, so the first word after a pause opens about 20 ms
  late. With the gate's usual attack that is a slightly softer start.
- In our tests (`src/denoise/tests.rs`) a synthetic vowel scored 0.73 in its
  first frame and 0.89 in the second, while a cough peaked at 0.74, a hiss at
  0.67 and key clicks at 0.53. A real cough can score higher, and a cough in
  the middle of a sentence passes, since the gate is already open then.

The voice check moves to each new chain with the gate, like the suppressor
itself, so editing the chain doesn't restart it.

## Range

`rangeDb` limits how much is taken away. -100 (Full) removes all it can. Light
(-12 dB) and Medium (-24 dB) leave a little of the room, which sounds more
natural and hides any watery artefacts. The live readout shows the average cut
across the speech bands (200 Hz to 4 kHz).

## Real-time safety and edits

Everything is allocated when the chain is prepared. The FFTs use `realfft`
plans and scratch buffers made up front, so the audio thread never allocates.
`tests/realtime_chain.rs` checks this.

Like a plugin, the suppressor runs once per block and keeps its state across
chain edits: the new chain takes over the running state on the audio thread,
and the outgoing chain fades out on a frozen copy of the filter. Editing the
chain doesn't restart it or let noise burst through.

## Cost and limits

About 0.8% of one core at 48 kHz, and 1.7% at 96 kHz (`dsp_bench`). Inline
mode skips the fast path, so it costs a little less: 0.7% and 1.4%.

- It removes steady noise. Keyboard clicks and other short sounds are turned
  down less than with an inline suppressor that can look ahead.
- RNNoise's model was trained on real rooms. Some synthetic noise, such as
  pure low rumble mixed with white noise, is turned down by only about 5 dB;
  a high-pass before it helps.
- Compared with running RNNoise inline, it removes about 5–10 dB less noise
  between words (22–23 dB instead of 27–33 dB in our tests), in exchange for
  adding no delay. yap's inline mode, which applies RNNoise's gains through
  the same filter, gained less than that in its own test (above); real
  speech and noise may differ.
