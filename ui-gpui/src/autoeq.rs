//! Headphone corrections as AutoEq (autoeq.app) and Equalizer APO write them:
//! a preamp and a list of filters, or a "GraphicEQ" curve of many points,
//! which is matched with our own bands.

use std::path::Path;

use crate::chain_types::{EffectConfig, EffectKind, EqBand, EqShape};
use crate::eq_canvas::response_db_at;
use crate::eq_editor::MAX_BANDS;
use crate::update::curl;

/// Where AutoEq's published profiles live.
pub const REPO: &str = "https://github.com/jaakkopasanen/AutoEq";
const INDEX_URL: &str =
    "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md";
const RAW_RESULTS: &str =
    "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/";

/// One headphone profile from AutoEq's index.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub source: String,
    pub form: &'static str,
    /// Validated 3-segment percent-encoded directory under `results/`.
    pub path: String,
    name_lower: String,
    haystack: String,
}

impl Entry {
    /// Raw URL of this headphone's Equalizer APO ParametricEQ file.
    pub fn parametric_url(&self) -> String {
        let leaf = self.path.rsplit('/').next().unwrap_or(&self.path);
        format!("{RAW_RESULTS}{}/{}%20ParametricEQ.txt", self.path, leaf)
    }

    /// GitHub folder page for this measurement.
    pub fn page_url(&self) -> String {
        format!("{REPO}/tree/master/results/{}", self.path)
    }
}

fn is_safe_path(path: &str) -> bool {
    let mut count = 0usize;
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return false;
        }
        if segment.chars().any(|c| {
            !c.is_ascii()
                || c.is_ascii_control()
                || c.is_ascii_whitespace()
                || matches!(c, '\\' | '#' | '?' | '<' | '>' | '"' | '\'' | '`')
        }) {
            return false;
        }
        count += 1;
    }
    count == 3
}

fn infer_form(rig_segment: &str) -> &'static str {
    let lower = rig_segment.to_ascii_lowercase();
    if lower.contains("over-ear") {
        "Over-ear"
    } else if lower.contains("in-ear") {
        "In-ear"
    } else if lower.contains("earbud") {
        "Earbud"
    } else {
        ""
    }
}

fn source_rank(source: &str) -> u8 {
    let lower = source.to_ascii_lowercase();
    if lower.starts_with("oratory1990") {
        0
    } else if lower.starts_with("crinacle") {
        1
    } else if lower.starts_with("rtings") {
        2
    } else if lower.starts_with("innerfidelity") {
        3
    } else if lower.starts_with("headphone.com") {
        4
    } else {
        5
    }
}

/// Reads AutoEq's `results/INDEX.md` into searchable entries, dropping unsafe paths.
pub fn parse_index(markdown: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for line in markdown.lines() {
        let Some(rest) = line.trim().strip_prefix("- [") else {
            continue;
        };
        let Some((name, after_name)) = rest.split_once("](./") else {
            continue;
        };
        let Some((path, source)) = after_name.rsplit_once(") by ") else {
            continue;
        };
        let name = name.trim();
        let source = source.trim();
        if name.is_empty() || source.is_empty() || !is_safe_path(path) {
            continue;
        }
        let rig = path.split('/').nth(1).unwrap_or_default();
        let form = infer_form(rig);
        let name_lower = name.to_lowercase();
        let haystack = if form.is_empty() {
            format!("{name_lower} {}", source.to_lowercase())
        } else {
            format!(
                "{name_lower} {} {}",
                source.to_lowercase(),
                form.to_lowercase()
            )
        };
        entries.push(Entry {
            name: name.to_owned(),
            source: source.to_owned(),
            form,
            path: path.to_owned(),
            name_lower,
            haystack,
        });
    }
    entries
}

/// Filters and ranks AutoEq profiles, returning up to `limit` items and the total match count.
pub fn search<'a>(entries: &'a [Entry], query: &str, limit: usize) -> (Vec<&'a Entry>, usize) {
    let trimmed = query.trim().to_lowercase();
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    let mut matched: Vec<&Entry> = if words.is_empty() {
        entries.iter().collect()
    } else {
        entries
            .iter()
            .filter(|entry| words.iter().all(|word| entry.haystack.contains(word)))
            .collect()
    };
    let total = matched.len();
    if words.is_empty() {
        matched.sort_by(|a, b| {
            source_rank(&a.source)
                .cmp(&source_rank(&b.source))
                .then_with(|| a.name_lower.cmp(&b.name_lower))
        });
    } else {
        let match_tier = |entry: &Entry| -> u8 {
            if entry.name_lower == trimmed {
                0
            } else if entry.name_lower.starts_with(&trimmed) {
                1
            } else if words.iter().all(|word| entry.name_lower.contains(word)) {
                2
            } else {
                3
            }
        };
        matched.sort_by(|a, b| {
            match_tier(a)
                .cmp(&match_tier(b))
                .then_with(|| source_rank(&a.source).cmp(&source_rank(&b.source)))
                .then_with(|| a.name.len().cmp(&b.name.len()))
                .then_with(|| a.name_lower.cmp(&b.name_lower))
        });
    }
    matched.truncate(limit);
    (matched, total)
}

/// Downloads AutoEq's profile index from GitHub.
pub fn fetch_index() -> Result<Vec<Entry>, String> {
    let bytes = curl(&["--max-time", "25", "--max-filesize", "4000000", INDEX_URL])
        .map_err(|_| "AutoEq can't be reached right now.".to_owned())?;
    let text = String::from_utf8_lossy(&bytes);
    let entries = parse_index(&text);
    if entries.is_empty() {
        return Err("AutoEq's list looked empty. Try again later.".to_owned());
    }
    Ok(entries)
}

/// Downloads one headphone's ParametricEQ setup from AutoEq on GitHub.
pub fn fetch_profile(entry: &Entry) -> Result<String, String> {
    if !is_safe_path(&entry.path) {
        return Err("That AutoEq path is not valid.".to_owned());
    }
    let url = entry.parametric_url();
    let bytes = curl(&["--max-time", "20", "--max-filesize", "262144", &url])
        .map_err(|_| format!("Could not download {}.", entry.name))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub preamp_db: f32,
    pub bands: Vec<EqBand>,
    /// Filters left out: of an unknown type, or more than an EQ holds.
    pub skipped: usize,
}

pub fn parse(text: &str) -> Result<Profile, &'static str> {
    let mut preamp = None;
    let mut bands = Vec::new();
    let mut skipped = 0;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim().to_lowercase().replace('\u{2212}', "-");
        if let Some(points) = line.strip_prefix("graphiceq:") {
            return fit(&read_points(points)?);
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        if let Some(value) = line.strip_prefix("preamp:") {
            preamp = value
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite());
        } else if words
            .first()
            .is_some_and(|word| word.trim_end_matches(':') == "filter")
        {
            match read_filter(&words) {
                Some(band) => bands.push(band),
                None => skipped += 1,
            }
        }
    }
    if bands.is_empty() {
        return Err(
            "That is not an AutoEq setup. Copy or save its Parametric EQ or Graphic EQ text.",
        );
    }
    if bands.len() > MAX_BANDS {
        // The ones that change the sound the most stay, in their order.
        skipped += bands.len() - MAX_BANDS;
        let weight = |band: &EqBand| {
            if band.enabled {
                band.gain_db.abs()
            } else {
                -1.0
            }
        };
        while bands.len() > MAX_BANDS {
            let least =
                (0..bands.len()).min_by(|a, b| weight(&bands[*a]).total_cmp(&weight(&bands[*b])));
            bands.remove(least.unwrap_or(0));
        }
    }
    let preamp_db = preamp
        .unwrap_or_else(|| -loudest_boost(&bands))
        .clamp(-30.0, 30.0);
    Ok(Profile {
        preamp_db,
        bands,
        skipped,
    })
}

/// "Filter 1: ON PK Fc 105 Hz Gain 6.4 dB Q 0.70". A filter that is off keeps
/// its place; `None` is one we do not have.
fn read_filter(words: &[&str]) -> Option<EqBand> {
    let state = words
        .iter()
        .position(|word| matches!(*word, "on" | "off"))?;
    let shape = match *words.get(state + 1)? {
        "pk" | "peq" | "modal" => EqShape::Bell,
        "ls" | "lsc" | "lsq" => EqShape::LowShelf,
        "hs" | "hsc" | "hsq" => EqShape::HighShelf,
        "hp" | "hpq" => EqShape::LowCut,
        "lp" | "lpq" => EqShape::HighCut,
        "no" => EqShape::Notch,
        "bp" => EqShape::BandPass,
        _ => return None,
    };
    let number = |name: &str| -> Option<f32> {
        let at = words.iter().position(|word| *word == name)?;
        words
            .get(at + 1)?
            .parse()
            .ok()
            .filter(|value: &f32| value.is_finite())
    };
    Some(EqBand {
        shape,
        enabled: words[state] == "on",
        frequency_hz: number("fc")?.clamp(20.0, 20_000.0),
        gain_db: number("gain").unwrap_or(0.0).clamp(-30.0, 30.0),
        q: number("q")
            .unwrap_or(if shape == EqShape::Bell { 1.41 } else { 0.707 })
            .clamp(0.1, 40.0),
        ..Default::default()
    })
}

/// "20 -0.2; 21 -0.2; …" as frequency and gain, lowest first.
fn read_points(text: &str) -> Result<Vec<(f64, f64)>, &'static str> {
    let mut points: Vec<(f64, f64)> = text
        .split(';')
        .filter_map(|pair| {
            let mut numbers = pair
                .split_whitespace()
                .map(|n| n.parse::<f64>().ok().filter(|n| n.is_finite()));
            Some((numbers.next()??, numbers.next()??))
        })
        .filter(|(hz, _)| *hz > 0.0)
        .collect();
    if points.len() < 2 {
        return Err("That GraphicEQ line has no points in it.");
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(points)
}

/// The curve at `hz`: straight lines between points, on a logarithmic scale.
fn curve_at(points: &[(f64, f64)], hz: f64) -> f64 {
    let after = points.partition_point(|(f, _)| *f <= hz);
    match (after.checked_sub(1).map(|i| points[i]), points.get(after)) {
        (Some((f0, g0)), Some((f1, g1))) => g0 + (g1 - g0) * (hz / f0).ln() / (f1 / f0).ln(),
        (Some((_, gain)), None) => gain,
        (None, next) => next.map_or(0.0, |p| p.1),
    }
}

/// Bells, at first side by side from 25 Hz to 16 kHz, whose sum follows the curve.
fn fit(points: &[(f64, f64)]) -> Result<Profile, &'static str> {
    let ratio = 640f64.powf(1.0 / (MAX_BANDS - 1) as f64);
    let centres: Vec<f64> = (0..MAX_BANDS)
        .map(|i| 25.0 * ratio.powi(i as i32))
        .collect();
    let grid: Vec<f64> = (0..160)
        .map(|i| 22.0 * 800f64.powf(f64::from(i) / 159.0))
        .collect();
    let wanted: Vec<f64> = grid.iter().map(|hz| curve_at(points, *hz)).collect();
    // The level common to all of it goes to the preamp.
    let mut level = 0.0;
    let q = (ratio.sqrt() / (ratio - 1.0)) as f32;
    let mut bands: Vec<EqBand> = centres
        .iter()
        .map(|hz| EqBand {
            frequency_hz: *hz as f32,
            q,
            ..Default::default()
        })
        .collect();
    let response = |band: &EqBand| -> Vec<f64> {
        let band = [*band];
        grid.iter().map(|hz| response_db_at(&band, *hz)).collect()
    };
    let squares = |missing: &[f64]| missing.iter().map(|m| m * m).sum::<f64>();
    // Each bell in turn moves its gain, place and width by what leaves the
    // least missing, until they settle. The place and width follow later, when
    // the gains are about right.
    let mut missing = wanted;
    for round in 0..120 {
        let common = missing.iter().sum::<f64>() / missing.len() as f64;
        let before = level;
        level = (level + common).clamp(-30.0, 30.0);
        missing.iter_mut().for_each(|m| *m -= level - before);
        for band in &mut bands {
            for part in 0..if round < 20 { 1 } else { 3 } {
                let turned = |by: f64| {
                    let mut next = *band;
                    match part {
                        0 => next.gain_db = (next.gain_db + by as f32).clamp(-30.0, 30.0),
                        1 => {
                            next.frequency_hz =
                                (next.frequency_hz * by.exp() as f32).clamp(20.0, 20_000.0)
                        }
                        _ => next.q = (next.q * by.exp() as f32).clamp(0.4, 6.0),
                    }
                    next
                };
                let (nudge, most) = if part == 0 { (0.1, 6.0) } else { (0.01, 0.1) };
                let now = response(band);
                let slope: Vec<f64> = response(&turned(nudge))
                    .iter()
                    .zip(&now)
                    .map(|(next, now)| (next - now) / nudge)
                    .collect();
                let step = missing.iter().zip(&slope).map(|(m, s)| m * s).sum::<f64>()
                    / (squares(&slope) + 1e-3);
                let next = turned(step.clamp(-most, most));
                let after: Vec<f64> = response(&next)
                    .iter()
                    .zip(&now)
                    .zip(&missing)
                    .map(|((next, now), m)| m - (next - now))
                    .collect();
                if squares(&after) < squares(&missing) {
                    (*band, missing) = (next, after);
                }
            }
        }
    }
    bands.sort_by(|a, b| a.frequency_hz.total_cmp(&b.frequency_hz));
    for band in &mut bands {
        band.gain_db = (band.gain_db * 100.0).round() / 100.0;
        band.frequency_hz = band.frequency_hz.round();
        band.q = (band.q * 100.0).round() / 100.0;
    }
    Ok(Profile {
        preamp_db: ((level * 10.0).round() / 10.0) as f32,
        bands,
        skipped: 0,
    })
}

/// The most the bands together turn anything up, in dB.
fn loudest_boost(bands: &[EqBand]) -> f32 {
    (0..200)
        .map(|i| response_db_at(bands, 20.0 * 1000f64.powf(f64::from(i) / 199.0)))
        .fold(0.0, f64::max) as f32
}

/// The headphones a file is for: "Sennheiser HD 650 ParametricEQ.txt".
pub fn name_from_file(path: &Path) -> Option<String> {
    let mut name = path.file_stem()?.to_string_lossy().trim().to_owned();
    for ending in [
        "ParametricEQ",
        "GraphicEQ",
        "FixedBandEQ",
        "Parametric EQ",
        "Graphic EQ",
    ] {
        // Compared as bytes: a cut inside a letter would not match anyway.
        let at = name.len().saturating_sub(ending.len());
        if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(ending) {
            name.truncate(at);
        }
    }
    let name: String = name
        .trim_matches([' ', '_', '-'])
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    (!name.is_empty()).then_some(name)
}

pub fn effect(profile: Profile, name: Option<String>) -> EffectConfig {
    EffectConfig {
        kind: EffectKind::Equalizer,
        frequency_hz: 1000.0,
        output_db: profile.preamp_db,
        bands: Some(profile.bands),
        label: Some(name.unwrap_or_else(|| "AutoEq".into())),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD650: &str = "Preamp: -6.1 dB
Filter 1: ON LSC Fc 105 Hz Gain 6.4 dB Q 0.70
Filter 2: ON PK Fc 8800 Hz Gain 5.1 dB Q 1.42
Filter 3: ON PK Fc 118 Hz Gain -3.1 dB Q 0.50
Filter 4: ON PK Fc 37 Hz Gain 0.7 dB Q 3.96
Filter 5: ON PK Fc 3169 Hz Gain -1.7 dB Q 3.89
Filter 6: ON HSC Fc 10000 Hz Gain -2.1 dB Q 0.70
Filter 7: ON PK Fc 1227 Hz Gain -1.2 dB Q 2.53
Filter 8: ON PK Fc 2055 Hz Gain 1.2 dB Q 3.23
Filter 9: ON PK Fc 587 Hz Gain 0.4 dB Q 1.19
Filter 10: OFF PK Fc 5332 Hz Gain -1.1 dB Q 5.75
";

    #[test]
    fn reads_a_parametric_profile() {
        let profile = parse(HD650).unwrap();
        assert_eq!(
            (profile.preamp_db, profile.bands.len(), profile.skipped),
            (-6.1, 10, 0)
        );
        assert_eq!(profile.bands[0].shape, EqShape::LowShelf);
        assert_eq!(
            (
                profile.bands[1].frequency_hz,
                profile.bands[1].gain_db,
                profile.bands[1].q
            ),
            (8800.0, 5.1, 1.42)
        );
        assert!(profile.bands[8].enabled && !profile.bands[9].enabled);
        // AutoEq's preamp leaves no boost above 0 dB, which only holds when
        // the filters mean the same here.
        assert!(
            (loudest_boost(&profile.bands) - 6.1).abs() < 0.4,
            "{}",
            loudest_boost(&profile.bands)
        );
        // Windows line ends, a byte order mark, and no preamp.
        let bare = HD650
            .replace('\n', "\r\n")
            .replace("Preamp: -6.1 dB", "\u{feff}");
        assert!((parse(&bare).unwrap().preamp_db + 6.1).abs() < 0.4);
    }

    #[test]
    fn follows_a_graphic_curve() {
        let source = parse(HD650).unwrap();
        let mut line = String::from("GraphicEQ: ");
        let mut hz = 20.0f64;
        while hz < 19_900.0 {
            line += &format!("{hz:.0} {:.1}; ", response_db_at(&source.bands, hz) - 6.1);
            hz *= 1.055;
        }
        let profile = parse(&line).unwrap();
        for hz in [
            30.0, 60.0, 105.0, 200.0, 440.0, 1000.0, 2000.0, 5000.0, 8800.0, 12_000.0,
        ] {
            let want = response_db_at(&source.bands, hz) - 6.1;
            let got = response_db_at(&profile.bands, hz) + f64::from(profile.preamp_db);
            assert!((want - got).abs() < 0.5, "{hz} Hz: {got} instead of {want}");
        }
    }

    #[test]
    fn keeps_the_strongest_filters_and_refuses_other_text() {
        let many: String = (1..=20)
            .map(|i| format!("Filter {i}: ON PK Fc {} Hz Gain {i} dB Q 1\n", i * 100))
            .collect();
        let profile = parse(&format!("{many}Filter 21: ON XX Fc 10 Hz\n")).unwrap();
        assert_eq!((profile.bands.len(), profile.skipped), (MAX_BANDS, 5));
        assert_eq!(profile.bands[0].gain_db, 5.0);
        for text in [
            "",
            "hello",
            "GraphicEQ: ",
            "https://www.autoeq.app/",
            "Preamp: -3 dB",
            "GraphicEQ: 20 nan; x",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn names_come_from_the_file() {
        let name = |file: &str| name_from_file(Path::new(file));
        assert_eq!(
            name("C:/x/Sennheiser HD 650 ParametricEQ.txt").as_deref(),
            Some("Sennheiser HD 650")
        );
        assert_eq!(
            name("Moondrop Aria (sample 1) GraphicEQ.txt").as_deref(),
            Some("Moondrop Aria (sample 1)")
        );
        assert_eq!(name("ParametricEQ.txt"), None);
        assert_eq!(name("é.txt").as_deref(), Some("é"));
    }

    #[test]
    fn parses_index_and_rejects_unsafe_paths() {
        let sample = "\
# Index
- [Sennheiser HD 650](./oratory1990/over-ear/Sennheiser%20HD%20650) by oratory1990
- [1MORE Aero (ANC Off)](./HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)) by HypetheSonics on GRAS RA0045
- [AüR Audio Aure](./Kazi/in-ear/A%C3%BCR%20Audio%20Aure) by Kazi
- [Bad Traversal](./../secret/foo) by evil
- [Bad Query](./oratory1990/over-ear/foo?x=1) by evil
- [Bad Depth](./oratory1990/too/many/parts) by evil
";
        let entries = parse_index(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "Sennheiser HD 650");
        assert_eq!(entries[0].form, "Over-ear");
        assert_eq!(
            entries[0].parametric_url(),
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/oratory1990/over-ear/Sennheiser%20HD%20650/Sennheiser%20HD%20650%20ParametricEQ.txt"
        );
        assert_eq!(entries[1].name, "1MORE Aero (ANC Off)");
        assert_eq!(entries[1].form, "In-ear");
        assert_eq!(entries[1].source, "HypetheSonics on GRAS RA0045");
        assert_eq!(entries[2].name, "AüR Audio Aure");
    }

    #[test]
    fn ranks_exact_and_preferred_sources_first() {
        let sample = "\
- [Sennheiser HD 650 (worn earpads)](./oratory1990/over-ear/Sennheiser%20HD%20650%20(worn%20earpads)) by oratory1990
- [Sennheiser HD 650](./Rtings/HMS%20II.3%20over-ear/Sennheiser%20HD%20650) by Rtings on HMS II.3
- [Sennheiser HD 650](./oratory1990/over-ear/Sennheiser%20HD%20650) by oratory1990
- [Apple AirPods Pro](./crinacle/711%20in-ear/Apple%20AirPods%20Pro) by crinacle on 711
";
        let entries = parse_index(sample);
        let (found, total) = search(&entries, "hd 650", 10);
        assert_eq!(total, 3);
        assert_eq!(found[0].name, "Sennheiser HD 650");
        assert_eq!(found[0].source, "oratory1990");
        assert_eq!(found[1].name, "Sennheiser HD 650 (worn earpads)");
        assert_eq!(found[2].source, "Rtings on HMS II.3");

        let (rtings, count) = search(&entries, "hd 650 rtings", 10);
        assert_eq!(count, 1);
        assert_eq!(rtings[0].source, "Rtings on HMS II.3");
    }
}
