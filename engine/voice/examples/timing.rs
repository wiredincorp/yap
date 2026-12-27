//! How long the slow parts take: `cargo run --release -p yap-voice --example timing`.

use std::time::Instant;

use yap_voice::advise::{Goal, Strength, advise};
use yap_voice::{measure, picture, render, synth};

fn main() {
    let clip = synth::voice(48_000, 12.0, &synth::Voice::default());
    let time = |what: &str, work: &mut dyn FnMut()| {
        let start = Instant::now();
        work();
        println!("{what}: {:.0} ms", start.elapsed().as_secs_f64() * 1000.0);
    };
    let analysis = measure::analyze(&clip);
    time("analyze 12 s", &mut || drop(measure::analyze(&clip)));
    time("spectrogram 900x360", &mut || {
        drop(picture::spectrogram(&clip, 900, 360))
    });
    for goal in Goal::ALL {
        time(&format!("advise {goal:?}"), &mut || {
            drop(advise(
                &clip,
                &analysis,
                None,
                goal,
                Strength::Balanced,
                false,
            ));
        });
    }
    for goal in Goal::ALL {
        let advice = advise(&clip, &analysis, None, goal, Strength::Balanced, false).unwrap();
        time(&format!("render {goal:?}"), &mut || {
            drop(render::render(&clip, &advice.chain))
        });
        println!("  {:?}", render::render(&clip, &advice.chain).unwrap().cost);
    }
}
