# Tune

Live pitch correction: the sound of the Tune effect in [yap](../../README.md). It follows one
voice, picks the nearest note you allow and moves the voice there.

It is a plain Rust library with no dependencies and no unsafe code, and it knows nothing of yap
or Windows. All memory is reserved in `Tuner::new`, so `process` is safe to call on an audio
thread.

```rust
use yap_tune::{Settings, Tuner, Version};

let mut tuner = Tuner::new(48_000, Version::Quick);
tuner.set(Settings { speed_ms: 0.0, ..Settings::default() }); // at once: the robot
let mut block = [0.0_f32; 128]; // mono, any length
tuner.process(&mut block, None);
```

`Version::Quick` is for hearing yourself. `Version::Careful` plays 20 ms later, starts notes on
pitch and leaves speech alone.

## Try it

Run your own voice through it (a 16-bit mono WAV), from the root of the repository:

```sh
cargo run --release -p yap-tune --example hear -- in.wav out.wav heard.csv
```

`--example measure` prints the delay, the accuracy and the processing time, and
`--example versions` compares the two versions. `cargo test -p yap-tune` runs the tests, which
sing with synthetic voices.

## License

MIT or Apache-2.0, as you prefer, like the rest of yap.
