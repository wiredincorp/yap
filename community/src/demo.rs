//! Made-up presets by made-up people, to try the app with. Every one goes
//! through the same checks as a real one and works in yap.

use serde_json::{Value, json};

use crate::package::{License, Package, Plugin};
use crate::service::Service;

/// How many there are: enough to see that long lists stay quick.
pub const COUNT: usize = 1_200;

/// Presets by hand: name, words, creator, tags, chain, how often added.
type Entry = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    Sound,
    u64,
);

#[derive(Clone, Copy)]
enum Sound {
    Radio,
    Clean,
    Glass,
    Velvet,
    Hall,
    Tape,
    Robot,
    Phone,
    Tuned,
    Noisy,
    Wide,
    Game,
    /// With a plugin the service knows.
    Air,
    Smooth,
    Color,
    /// With one it does not.
    Unknown,
}

use Sound::*;

const FIRST: [Entry; 24] = [
    (
        "Late Night Radio",
        "Close, low and smooth, for talking after midnight",
        "moth-hour",
        &["radio", "warm", "podcast"],
        Radio,
        18_420,
    ),
    (
        "Glass Ceiling",
        "Airy pop lead that stays soft on the S",
        "ivy_lane",
        &["singing", "bright"],
        Glass,
        15_310,
    ),
    (
        "Just Clean",
        "Does very little, and that's the point",
        "plainspoken",
        &["clean", "calls"],
        Clean,
        14_077,
    ),
    (
        "Velvet Room",
        "A dark room and a slow voice",
        "moth-hour",
        &["dark", "warm", "singing"],
        Velvet,
        11_950,
    ),
    (
        "Squad Leader",
        "Cuts through gunfire without shouting",
        "fragment",
        &["gaming"],
        Game,
        10_864,
    ),
    (
        "Cathedral at 3 AM",
        "Long hall that steps back while you sing",
        "low-tide",
        &["singing", "wide"],
        Hall,
        9_730,
    ),
    (
        "Hard Tuned",
        "Straight to the note, no apology",
        "nightbus",
        &["rap", "robot"],
        Tuned,
        9_214,
    ),
    (
        "Fan Next to the Mic",
        "For loud rooms and louder laptops",
        "plainspoken",
        &["noisy room", "calls", "streaming"],
        Noisy,
        8_655,
    ),
    (
        "Cassette 4",
        "Fourth copy of a copy",
        "tape-ghost",
        &["lo-fi", "warm"],
        Tape,
        8_120,
    ),
    (
        "Air Lift",
        "Clean chain with a little Fresh Air on top",
        "ivy_lane",
        &["singing", "bright"],
        Air,
        7_402,
    ),
    (
        "Unit 7",
        "Friendly robot, still easy to understand",
        "solder",
        &["robot", "character"],
        Robot,
        6_988,
    ),
    (
        "Payphone",
        "Someone calling from 1994",
        "tape-ghost",
        &["character", "lo-fi"],
        Phone,
        6_310,
    ),
    (
        "Two of You",
        "Doubles left and right, dry in the middle",
        "nightbus",
        &["wide", "rap"],
        Wide,
        5_871,
    ),
    (
        "De-harsh Lead",
        "soothe2 catches what an EQ can't",
        "ivy_lane",
        &["singing", "clean"],
        Smooth,
        5_140,
    ),
    (
        "Audiobook Neutral",
        "Even from the first page to the last",
        "paperweight",
        &["podcast", "clean"],
        Clean,
        4_702,
    ),
    (
        "Garage Tape",
        "RC-20 wobble on a dry vocal",
        "tape-ghost",
        &["lo-fi", "character"],
        Color,
        4_266,
    ),
    (
        "Stream Starter",
        "Loud enough, quiet between words",
        "fragment",
        &["streaming", "gaming"],
        Game,
        3_954,
    ),
    (
        "Choir of One",
        "Wide doubles into a big hall",
        "low-tide",
        &["singing", "wide"],
        Hall,
        3_310,
    ),
    (
        "Morning Show",
        "Bright and quick, coffee included",
        "paperweight",
        &["radio", "bright"],
        Radio,
        2_875,
    ),
    (
        "Basement Mumble",
        "For quiet rappers in quiet houses",
        "nightbus",
        &["rap", "dark"],
        Velvet,
        2_431,
    ),
    (
        "Widener I Built",
        "Uses my own little plugin, works without it",
        "solder",
        &["wide"],
        Unknown,
        640,
    ),
    (
        "Mechanical Keys",
        "Clacky keyboard, calm voice",
        "fragment",
        &["noisy room", "gaming"],
        Noisy,
        2_120,
    ),
    (
        "Soft Landing",
        "Natural singing with gentle tuning",
        "low-tide",
        &["singing", "warm"],
        Tuned,
        1_990,
    ),
    (
        "Intercom",
        "Now boarding at gate nine",
        "solder",
        &["character", "radio"],
        Phone,
        1_455,
    ),
];

const PEOPLE: [&str; 20] = [
    "moth-hour",
    "ivy_lane",
    "plainspoken",
    "fragment",
    "low-tide",
    "nightbus",
    "tape-ghost",
    "solder",
    "paperweight",
    "kilohertz",
    "quiet-riot",
    "marrow",
    "sundial",
    "oat_milk",
    "vowel",
    "hexagon",
    "third-rail",
    "lantern",
    "pocketwatch",
    "greyscale",
];
const FIRST_WORDS: [&str; 30] = [
    "Amber", "Hollow", "Paper", "Neon", "Quiet", "Copper", "Distant", "Heavy", "Little",
    "Northern", "Silver", "Slow", "Static", "Summer", "Tall", "Winter", "Midnight", "Plastic",
    "Gentle", "Electric", "Broken", "Golden", "Hidden", "Second", "Open", "Marble", "Faded",
    "Bare", "Royal", "Salt",
];
const LAST_WORDS: [&str; 30] = [
    "Room", "Signal", "Voice", "Echo", "Street", "Machine", "Letter", "Garden", "Tape", "Window",
    "Station", "Choir", "Bloom", "Harbor", "Mirror", "Motel", "Orbit", "Parade", "River", "Stairs",
    "Theater", "Tunnel", "Whisper", "Kitchen", "Balcony", "Engine", "Lake", "Attic", "Lobby",
    "Desk",
];

/// The same numbers every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[(self.roll() % all.len() as u64) as usize]
    }

    /// From `least` to `most`, in tenths.
    fn between(&mut self, least: f64, most: f64) -> f64 {
        let share = (self.roll() % 1001) as f64 / 1000.0;
        ((least + (most - least) * share) * 10.0).round() / 10.0
    }
}

fn cut(hz: f64, slope: f64) -> Value {
    json!({ "kind": "highPass", "frequencyHz": hz, "slopeDb": slope })
}

/// Bands as shape, frequency, gain and Q.
fn eq(bands: &[(&str, f64, f64, f64)]) -> Value {
    let bands: Vec<Value> = bands
        .iter()
        .map(|(shape, hz, gain, q)| {
            json!({ "shape": shape, "frequencyHz": hz, "gainDb": gain, "q": q })
        })
        .collect();
    json!({ "kind": "equalizer", "bands": bands })
}

fn comp(threshold: f64, ratio: f64, gain: f64, character: &str) -> Value {
    json!({ "kind": "compressor", "thresholdDb": threshold, "ratio": ratio, "kneeDb": 8.0,
        "attackMs": 10.0, "releaseMs": 130.0, "gainDb": gain, "character": character })
}

fn gate(threshold: f64) -> Value {
    json!({ "kind": "gate", "thresholdDb": threshold, "rangeDb": -16.0, "attackMs": 1.0,
        "holdMs": 80.0, "releaseMs": 180.0 })
}

fn limit(gain: f64) -> Value {
    json!({ "kind": "limiter", "gainDb": gain, "ceilingDb": -1.0, "releaseMs": 120.0 })
}

fn reverb(style: &str, decay: f64, mix: f64, duck: f64) -> Value {
    json!({ "kind": "reverb", "mix": mix, "reverb": { "style": style, "decayS": decay, "duckDb": duck } })
}

fn warm(style: &str, drive: f64, mix: f64) -> Value {
    json!({ "kind": "saturation", "mix": mix, "saturation": { "style": style, "driveDb": drive } })
}

fn plugin(plugin: Plugin) -> Value {
    json!({ "kind": "plugin", "plugin": plugin })
}

/// Plugins the demo service knows. The class IDs are the real ones, which
/// tools/capture-native-pages.ps1 uses too.
pub fn known_plugins() -> [Plugin; 3] {
    [
        (
            "F2A24CCD9800AC4900439BB9001CB96A",
            "Fresh Air",
            "Slate Digital",
        ),
        ("01EFCDAB8291EBFA4F656B5353746842", "soothe2", "oeksound"),
        (
            "01EFCDAB8291EBFA786C6E4178615243",
            "RC-20 Retro Color",
            "XLN Audio",
        ),
    ]
    .map(|(class, name, vendor)| Plugin {
        class_id: class.into(),
        name: name.into(),
        vendor: vendor.into(),
        version: String::new(),
    })
}

fn chain(sound: Sound, dice: &mut Dice) -> Vec<Value> {
    let hz = dice.between(65.0, 95.0).round();
    let lift = dice.between(1.0, 3.5);
    let mud = dice.between(-3.5, -1.0);
    let [air, smooth, color] = known_plugins();
    match sound {
        Radio => vec![
            cut(hz, 18.0),
            gate(-48.0),
            eq(&[("lowShelf", 120.0, lift, 0.707), ("bell", 350.0, mud, 1.2)]),
            comp(-24.0, 4.0, 4.0, "smooth"),
            eq(&[
                ("bell", 4000.0, 2.0, 0.9),
                ("highShelf", 10_000.0, lift, 0.707),
            ]),
            limit(2.0),
        ],
        Clean => vec![
            cut(hz, 12.0),
            eq(&[("bell", 280.0, mud, 1.0)]),
            comp(-18.0, 2.0, 3.0, "clean"),
            limit(3.0),
        ],
        Glass => vec![
            cut(hz + 25.0, 24.0),
            eq(&[
                ("bell", 420.0, mud, 1.1),
                ("highShelf", 9000.0, lift + 2.0, 0.707),
            ]),
            comp(-22.0, 3.0, 3.5, "smooth"),
            warm("exciter", dice.between(6.0, 14.0), 40.0),
            reverb("plate", 1.6, 14.0, 4.0),
            limit(2.0),
        ],
        Velvet => vec![
            cut(hz - 10.0, 12.0),
            eq(&[
                ("lowShelf", 160.0, lift, 0.707),
                ("highShelf", 7000.0, mud - 2.0, 0.707),
            ]),
            comp(-26.0, 3.5, 4.0, "glue"),
            warm("tube", dice.between(6.0, 12.0), 55.0),
            reverb("room", 0.7, 12.0, 0.0),
            limit(2.5),
        ],
        Hall => vec![
            cut(hz + 10.0, 18.0),
            comp(-20.0, 2.5, 2.5, "smooth"),
            json!({ "kind": "doubler", "mix": 25.0, "doubler": { "cents": 7.0, "width": 100.0 } }),
            reverb("hall", dice.between(3.0, 8.0), 30.0, 8.0),
            limit(2.0),
        ],
        Tape => vec![
            eq(&[
                ("lowCut", 140.0, 0.0, 0.707),
                ("highCut", 6500.0, 0.0, 0.707),
                ("bell", 1200.0, lift, 0.8),
            ]),
            comp(-28.0, 5.0, 5.0, "glue"),
            warm("tape", dice.between(14.0, 24.0), 90.0),
            limit(1.0),
        ],
        Robot => vec![
            cut(120.0, 24.0),
            json!({ "kind": "tune", "tune": { "speedMs": 0.0, "scale": "minorPentatonic", "tonic": 9, "notes": 661 } }),
            json!({ "kind": "pitch", "semitones": -3.0, "mix": dice.between(35.0, 60.0) }),
            warm("console", 16.0, 70.0),
            json!({ "kind": "delay", "mix": 18.0, "delay": { "timeMs": 18.0, "feedback": 35.0 } }),
            limit(1.0),
        ],
        Phone => vec![
            eq(&[
                ("lowCut", 420.0, 0.0, 0.9),
                ("highCut", 3200.0, 0.0, 0.9),
                ("bell", 1600.0, lift + 2.0, 1.4),
            ]),
            comp(-30.0, 8.0, 4.0, "punchy"),
            warm("console", dice.between(12.0, 26.0), 100.0),
            limit(0.0),
        ],
        Tuned => vec![
            cut(hz, 18.0),
            json!({ "kind": "tune", "tune": { "speedMs": dice.between(0.0, 60.0), "scale": "minor", "tonic": dice.roll() % 12, "notes": 2741 } }),
            comp(-24.0, 4.0, 4.0, "punchy"),
            eq(&[
                ("bell", 3200.0, lift, 0.9),
                ("highShelf", 11_000.0, 2.0, 0.707),
            ]),
            json!({ "kind": "delay", "mix": 14.0, "delay": { "note": "eighth", "bpm": 140.0, "feedback": 25.0, "duckDb": 9.0 } }),
            limit(3.0),
        ],
        Noisy => vec![
            cut(hz + 10.0, 24.0),
            json!({ "kind": "noiseSuppression", "highQuality": dice.roll().is_multiple_of(2) }),
            json!({ "kind": "gate", "thresholdDb": -42.0, "rangeDb": -18.0, "holdMs": 100.0, "voiceAware": true }),
            eq(&[("bell", 400.0, mud, 1.0), ("bell", 3000.0, lift, 1.0)]),
            comp(-20.0, 3.0, 3.0, "clean"),
            limit(3.0),
        ],
        Wide => vec![
            cut(hz, 12.0),
            comp(-24.0, 4.0, 4.0, "punchy"),
            json!({ "kind": "doubler", "mix": dice.between(35.0, 60.0), "doubler": { "cents": 11.0, "spacingMs": 18.0 } }),
            limit(2.0),
        ],
        Game => vec![
            cut(hz + 5.0, 18.0),
            gate(-45.0),
            eq(&[
                ("bell", 300.0, mud, 1.0),
                ("bell", 2500.0, lift, 0.8),
                ("highCut", 13_000.0, 0.0, 0.707),
            ]),
            comp(-22.0, 4.0, 4.0, "punchy"),
            limit(2.0),
        ],
        Air => vec![
            cut(hz, 12.0),
            comp(-20.0, 3.0, 3.0, "smooth"),
            plugin(air),
            limit(2.0),
        ],
        Smooth => vec![
            cut(hz, 18.0),
            plugin(smooth),
            comp(-22.0, 3.0, 3.5, "smooth"),
            limit(2.0),
        ],
        Color => vec![
            cut(hz, 12.0),
            comp(-26.0, 4.0, 4.0, "glue"),
            plugin(color),
            limit(1.0),
        ],
        Unknown => vec![
            cut(hz, 12.0),
            comp(-22.0, 3.0, 3.0, "clean"),
            plugin(Plugin {
                class_id: "5941502044454D4F2057494445000001".into(),
                name: "Little Widener".into(),
                vendor: "solder (homemade)".into(),
                version: "0.3.1".into(),
            }),
            json!({ "kind": "doubler", "mix": 20.0 }),
            limit(2.0),
        ],
    }
}

/// A service with the demo's presets, the newest shared shortly before `now`.
pub fn service(now: u64) -> Service {
    let mut service = Service::default();
    for plugin in known_plugins() {
        service.know(plugin);
    }
    for (index, (entry, adds, updated)) in entries(now).into_iter().enumerate() {
        debug_assert!(entry.check().is_ok(), "{index}: {:?}", entry.check());
        let owner = entry.creator.clone();
        service.seed(&owner, entry, adds, updated);
    }
    service
}

/// The presets, how often they were added and when they changed last.
pub fn entries(now: u64) -> Vec<(Package, u64, u64)> {
    const DAY: u64 = 86_400_000;
    let mut dice = Dice(7);
    let mut all = Vec::with_capacity(COUNT);
    for (title, about, creator, tags, sound, adds) in FIRST {
        let age = dice.roll() % (200 * DAY);
        let license = dice.pick(&License::ALL);
        all.push((
            Package {
                title: title.into(),
                about: about.into(),
                tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
                license,
                creator: creator.into(),
                effects: chain(sound, &mut dice),
            },
            adds,
            now.saturating_sub(age),
        ));
    }
    let sounds: [(Sound, &str, &[&str]); 12] = [
        (Radio, "Low and close", &["radio", "warm"]),
        (Clean, "Keeps out of the way", &["clean", "podcast"]),
        (Glass, "Light and airy", &["singing", "bright"]),
        (Velvet, "Dark and soft", &["dark", "warm"]),
        (Hall, "Far away and large", &["singing", "wide"]),
        (Tape, "Worn and wobbly", &["lo-fi"]),
        (Robot, "Not quite human", &["robot", "character"]),
        (Phone, "Down the line", &["character", "lo-fi"]),
        (Tuned, "On the note", &["singing", "rap"]),
        (Noisy, "Quiet in a loud room", &["noisy room", "calls"]),
        (Wide, "Left, right and you", &["wide", "rap"]),
        (Game, "Heard over the game", &["gaming", "streaming"]),
    ];
    while all.len() < COUNT {
        let (sound, about, tags) = dice.pick(&sounds);
        let title = format!("{} {}", dice.pick(&FIRST_WORDS), dice.pick(&LAST_WORDS));
        // Few are popular and most are not.
        let adds = 1_400 / (1 + dice.roll() % 400);
        all.push((
            Package {
                title,
                about: about.into(),
                tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
                license: dice.pick(&License::ALL),
                creator: dice.pick(&PEOPLE).into(),
                effects: chain(sound, &mut dice),
            },
            adds,
            now.saturating_sub(dice.roll() % (700 * DAY)),
        ));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::check_handle;
    use crate::service::{Method, Page, Request};

    #[test]
    fn every_demo_preset_passes_the_checks() {
        let all = entries(0);
        assert_eq!(all.len(), COUNT);
        for (package, ..) in &all {
            package
                .check()
                .unwrap_or_else(|says| panic!("{}: {says}", package.title));
            assert_eq!(&Package::parse(&package.to_text()).unwrap(), package);
            check_handle(&package.creator).unwrap();
            assert!(!package.tone().is_empty());
        }
    }

    #[test]
    fn the_demo_answers_like_a_service() {
        let mut service = service(1_800_000_000_000);
        let request = Request::new(Method::Get, "/v1/presets");
        let page: Page = service.handle(&request, 0).read().unwrap();
        assert_eq!((page.total, page.more), (300, true));
        assert_eq!(page.presets[0].title, "Late Night Radio");
        assert!(page.next.is_some());
    }

    /// The real service begins with the same plugins.
    #[test]
    fn the_known_plugins_are_in_the_database_too() {
        let sql = include_str!("../../community-api/migrations/0003_known_plugins.sql");
        for known in known_plugins() {
            let row = format!(
                "('{}', '{}', '{}')",
                known.class_id, known.name, known.vendor
            );
            assert!(sql.contains(&row), "{row}");
        }
    }

    /// `cargo test -p yap-community -- --ignored --nocapture sizes` prints what
    /// the estimates in docs/COMMUNITY-PRESETS.md start from.
    #[test]
    #[ignore = "prints sizes"]
    fn sizes() {
        let mut service = service(1_800_000_000_000);
        let mut sizes: Vec<usize> = entries(0)
            .iter()
            .map(|e| e.0.to_value().to_string().len())
            .collect();
        sizes.sort();
        let sum: usize = sizes.iter().sum();
        println!(
            "package: {} median, {} mean, {} most",
            sizes[COUNT / 2],
            sum / COUNT,
            sizes[COUNT - 1]
        );
        let request = Request::new(Method::Get, "/v1/presets");
        let page = service.handle(&request, 0).body.to_string();
        println!("page of 30: {}", page.len());
    }
}
