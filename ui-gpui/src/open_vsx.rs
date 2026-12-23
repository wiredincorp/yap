//! Themes from Open VSX, the open registry of VS Code extensions. An
//! extension is a zip file; only the theme files in it are ever read, and
//! nothing in it runs.

use std::io::Read;

use flate2::read::DeflateDecoder;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::themes::{Theme, read_json, tidy_name, vscode_colors};
use crate::update::curl;

/// The store itself.
pub const STORE: &str = "https://open-vsx.org";
const REGISTRY: &str = "https://open-vsx.org/api/";
/// How large an extension, one theme in it and all of it may be.
const MOST_PACKED: usize = 20 << 20;
const MOST_FILE: usize = 1 << 20;
const MOST_FILES: usize = 5_000;
const MOST_THEMES: usize = 40;

/// An extension the registry offers.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub namespace: String,
    pub name: String,
    pub title: String,
    pub about: String,
    pub downloads: u64,
}

impl Offer {
    /// What themes installed from it say they are from.
    pub fn source(&self) -> String {
        format!("open-vsx.org/extension/{}/{}", self.namespace, self.name)
    }
}

/// Part of an address in the registry: nothing that leads elsewhere.
fn is_plain(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn offers(answer: &Value) -> Vec<Offer> {
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
    let all = answer["extensions"].as_array().into_iter().flatten();
    all.filter_map(|entry| {
        let (namespace, name) = (text(&entry["namespace"]), text(&entry["name"]));
        let title = text(&entry["displayName"]);
        let offer = Offer {
            title: if title.is_empty() {
                name.clone()
            } else {
                title
            },
            about: text(&entry["description"]),
            downloads: entry["downloadCount"].as_u64().unwrap_or(0),
            namespace,
            name,
        };
        // Themes for files' icons share the category.
        let says = format!("{} {}", offer.name, offer.title).to_lowercase();
        let usable = is_plain(&offer.namespace) && is_plain(&offer.name);
        (usable && !says.contains("icon")).then_some(offer)
    })
    .collect()
}

/// The themes that match, or the most downloaded ones. Slow, as everything
/// that asks the registry.
pub fn search(query: &str) -> Result<Vec<Offer>, String> {
    let mut address = format!("{REGISTRY}-/search?category=Themes&size=50&sortOrder=desc&sortBy=");
    let query = query.trim();
    if query.is_empty() {
        address += "downloadCount";
    } else {
        address += &format!("relevance&query={}", encoded(query));
    }
    let answer = curl(&["--max-time", "30", "--max-filesize", "4000000", &address])
        .map_err(|_| "Open VSX can't be reached.")?;
    let answer = serde_json::from_slice(&answer).map_err(|_| "Open VSX gave an odd answer.")?;
    Ok(offers(&answer))
}

/// Only the pages of known places for code: extensions name theirs freely.
fn code_page(named: &str) -> Option<String> {
    let page = named.trim().trim_start_matches("git+");
    let page = page.strip_suffix(".git").unwrap_or(page);
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
    ["github.com/", "gitlab.com/", "codeberg.org/"]
        .iter()
        .any(|place| {
            let rest = page.strip_prefix("https://");
            let path = rest.and_then(|rest| rest.strip_prefix(place));
            path.is_some_and(|path| !path.is_empty() && path.chars().all(plain))
        })
        .then(|| page.to_owned())
}

/// Where the code of an extension is, or its page in the store.
pub fn repository(offer: &Offer) -> String {
    let address = format!("{REGISTRY}{}/{}", offer.namespace, offer.name);
    curl(&["--max-time", "10", "--max-filesize", "4000000", &address])
        .ok()
        .and_then(|about| serde_json::from_slice::<Value>(&about).ok())
        .and_then(|about| code_page(about["repository"].as_str()?))
        .unwrap_or_else(|| format!("https://{}", offer.source()))
}

/// Downloads an extension, checks it and reads the themes in it.
pub fn install(offer: &Offer) -> Result<Vec<Theme>, String> {
    let lost = |_| "Open VSX can't be reached.".to_owned();
    let address = format!("{REGISTRY}{}/{}", offer.namespace, offer.name);
    let about = curl(&["--max-time", "30", "--max-filesize", "4000000", &address]).map_err(lost)?;
    let about: Value =
        serde_json::from_slice(&about).map_err(|_| "Open VSX gave an odd answer.")?;
    let file = |kind: &str| {
        let address = about["files"][kind].as_str().unwrap_or_default();
        address
            .starts_with(REGISTRY)
            .then_some(address)
            .ok_or("Open VSX gave an odd answer.")
    };
    let (download, checksum) = (file("download")?, file("sha256")?);
    let sum = curl(&["--max-time", "30", "--max-filesize", "4096", checksum]).map_err(lost)?;
    let sum = String::from_utf8_lossy(&sum).trim().to_lowercase();
    let most = MOST_PACKED.to_string();
    let packed = curl(&["--max-time", "180", "--max-filesize", &most, download])
        .map_err(|_| "That theme could not be downloaded.")?;
    if packed.len() > MOST_PACKED {
        return Err("That extension is too large.".into());
    }
    let found: String = Sha256::digest(&packed)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if sum.split_whitespace().next() != Some(found.as_str()) {
        return Err("The download did not match its published checksum.".into());
    }
    themes_in(&packed, &offer.source())
}

// ---- The zip file ----

fn number(bytes: &[u8], at: usize, wide: usize) -> Option<usize> {
    let part = bytes.get(at..at.checked_add(wide)?)?;
    Some(
        part.iter()
            .rev()
            .fold(0, |all, b| (all << 8) | usize::from(*b)),
    )
}

struct Entry {
    name: String,
    method: usize,
    packed: usize,
    size: usize,
    /// Where its own header is.
    at: usize,
}

/// The list of files at the end of a zip.
fn entries(zip: &[u8]) -> Option<Vec<Entry>> {
    let last = zip.len().checked_sub(22)?;
    let end = (last.saturating_sub(65_535)..=last)
        .rev()
        .find(|at| zip[*at..].starts_with(b"PK\x05\x06"))?;
    let count = number(zip, end + 10, 2)?;
    if count > MOST_FILES {
        return None;
    }
    let mut at = number(zip, end + 16, 4)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let name = number(zip, at + 28, 2)?;
        let more = number(zip, at + 30, 2)? + number(zip, at + 32, 2)?;
        entries.push(Entry {
            name: String::from_utf8_lossy(zip.get(at + 46..at + 46 + name)?).into_owned(),
            method: number(zip, at + 10, 2)?,
            packed: number(zip, at + 20, 4)?,
            size: number(zip, at + 24, 4)?,
            at: number(zip, at + 42, 4)?,
        });
        at += 46 + name + more;
    }
    Some(entries)
}

/// One file of a zip, unless it is larger than a theme has reason to be.
fn unpack(zip: &[u8], entries: &[Entry], name: &str) -> Option<String> {
    let entry = entries
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(name))?;
    if entry.size > MOST_FILE || !zip.get(entry.at..)?.starts_with(b"PK\x03\x04") {
        return None;
    }
    let skip = number(zip, entry.at + 26, 2)? + number(zip, entry.at + 28, 2)?;
    let start = entry.at + 30 + skip;
    let packed = zip.get(start..start.checked_add(entry.packed)?)?;
    let mut bytes = Vec::new();
    match entry.method {
        0 => bytes.extend_from_slice(packed),
        8 => {
            // It may unpack to more than it says.
            let mut reader = DeflateDecoder::new(packed).take(MOST_FILE as u64 + 1);
            reader.read_to_end(&mut bytes).ok()?;
        }
        _ => return None,
    }
    (bytes.len() <= MOST_FILE).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// `path` as seen from the folder of `from`, both inside the extension.
fn beside(from: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// A theme file with what it includes underneath.
fn read_theme(zip: &[u8], entries: &[Entry], path: &str, depth: usize) -> Option<Value> {
    let mut theme = read_json(&unpack(zip, entries, path)?).ok()?;
    if let Some(include) = theme["include"].as_str().filter(|_| depth < 8) {
        let under = beside(path, include)
            .and_then(|path| read_theme(zip, entries, &path, depth + 1))
            .unwrap_or_default();
        for (key, value) in under["colors"].as_object().into_iter().flatten() {
            if theme["colors"][key].is_null() {
                theme["colors"][key] = value.clone();
            }
        }
    }
    Some(theme)
}

/// The colour themes of an extension's file.
pub fn themes_in(zip: &[u8], source: &str) -> Result<Vec<Theme>, String> {
    let entries = entries(zip).ok_or("That extension could not be read.")?;
    let manifest = unpack(zip, &entries, "extension/package.json")
        .and_then(|text| read_json(&text).ok())
        .ok_or("That extension could not be read.")?;
    let listed = manifest["contributes"]["themes"].as_array();
    let mut themes: Vec<Theme> = Vec::new();
    for entry in listed.into_iter().flatten().take(MOST_THEMES) {
        let path = entry["path"].as_str().unwrap_or_default();
        let Some(mut file) = beside("extension/package.json", path)
            .and_then(|path| read_theme(zip, &entries, &path, 0))
        else {
            continue;
        };
        if file["type"].is_null() && matches!(entry["uiTheme"].as_str(), Some("vs" | "hc-light")) {
            file["type"] = "light".into();
        }
        // Labels like "%themeLabel%" stand for a translation.
        let label = entry["label"].as_str().filter(|l| !l.starts_with('%'));
        let name = label.or(file["name"].as_str()).unwrap_or("Theme");
        if let Ok((light, colors)) = vscode_colors(&file) {
            themes.push(Theme {
                id: crate::store::new_id(),
                name: tidy_name(name),
                light,
                colors,
                built_in: false,
                source: Some(source.to_owned()),
            });
        }
    }
    if themes.is_empty() {
        return Err("There are no colour themes in that extension.".into());
    }
    Ok(themes)
}

#[cfg(test)]
pub mod tests {
    use std::io::Write;

    use serde_json::json;

    use super::*;
    use crate::themes::Layer;

    /// A zip with these files, every other one packed.
    pub fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        let (mut all, mut list) = (Vec::new(), Vec::new());
        for (index, (name, content)) in files.iter().enumerate() {
            let method = if index % 2 == 0 { 8u16 } else { 0 };
            let packed = if method == 8 {
                let mut packer =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                packer.write_all(content.as_bytes()).unwrap();
                packer.finish().unwrap()
            } else {
                content.as_bytes().to_vec()
            };
            let at = all.len() as u32;
            let mut sizes = Vec::new();
            sizes.extend_from_slice(&method.to_le_bytes());
            sizes.extend_from_slice(&[0; 8]);
            sizes.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            sizes.extend_from_slice(&(content.len() as u32).to_le_bytes());
            sizes.extend_from_slice(&(name.len() as u16).to_le_bytes());
            sizes.extend_from_slice(&[0; 2]);
            all.extend_from_slice(b"PK\x03\x04\x14\0\0\0");
            all.extend_from_slice(&sizes);
            all.extend_from_slice(name.as_bytes());
            all.extend_from_slice(&packed);
            list.extend_from_slice(b"PK\x01\x02\x14\0\x14\0\0\0");
            list.extend_from_slice(&sizes);
            list.extend_from_slice(&[0; 10]);
            list.extend_from_slice(&at.to_le_bytes());
            list.extend_from_slice(name.as_bytes());
        }
        let (at, count) = (all.len() as u32, files.len() as u16);
        all.extend_from_slice(&list);
        all.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        all.extend_from_slice(&count.to_le_bytes());
        all.extend_from_slice(&count.to_le_bytes());
        all.extend_from_slice(&(list.len() as u32).to_le_bytes());
        all.extend_from_slice(&at.to_le_bytes());
        all.extend_from_slice(&[0; 2]);
        all
    }

    fn manifest(paths: &[&str]) -> String {
        let themes: Vec<Value> = paths
            .iter()
            .map(|path| json!({ "label": "Dusk", "uiTheme": "vs-dark", "path": path }))
            .collect();
        json!({ "contributes": { "themes": themes } }).to_string()
    }

    #[test]
    fn reads_the_themes_of_an_extension() {
        let own =
            r##"{ "include": "../base.json", "colors": { "editor.background": "#101820", } }"##;
        let base =
            r##"{ "colors": { "editor.background": "#ffffff", "button.background": "#ff8800" } }"##;
        let zip = zip(&[
            (
                "extension/package.json",
                &manifest(&["./themes/dusk.json", "./missing.json"]),
            ),
            ("extension/themes/dusk.json", own),
            ("extension/base.json", base),
        ]);
        let themes = themes_in(&zip, "here").unwrap();
        assert_eq!(themes.len(), 1);
        assert_eq!((themes[0].name.as_str(), themes[0].light), ("Dusk", false));
        assert_eq!(themes[0].colors.get(Layer::Window), 0x101820FF);
        assert_eq!(themes[0].colors.get(Layer::Accent), 0xFF8800FF);
        assert_eq!(themes[0].source.as_deref(), Some("here"));
    }

    #[test]
    fn a_broken_or_hostile_file_is_refused() {
        let good = zip(&[("extension/package.json", &manifest(&["a.json"]))]);
        assert!(themes_in(&good, "").is_err(), "no themes");
        for cut in [0, 10, 40, good.len() - 30, good.len() - 1] {
            assert!(themes_in(&good[..cut], "").is_err());
        }
        // Every byte wrong in turn must not bring yap down.
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0xFF;
            let _ = themes_in(&bad, "");
        }
        let huge = " ".repeat(MOST_FILE + 1);
        let bomb = zip(&[("extension/package.json", &huge)]);
        assert!(themes_in(&bomb, "").is_err());
        assert_eq!(beside("extension/package.json", "../../x"), None);
        assert_eq!(
            beside("extension/a/b.json", "./../c.json").as_deref(),
            Some("extension/c.json")
        );
    }

    #[test]
    fn only_known_places_for_code_are_opened() {
        let page = code_page("git+https://github.com/a/dusk.git");
        assert_eq!(page.as_deref(), Some("https://github.com/a/dusk"));
        for odd in [
            "https://example.com/a",
            "http://github.com/a",
            "https://github.com/",
            "https://github.com/a?b",
            "https://github.com.example.com/a",
        ] {
            assert_eq!(code_page(odd), None, "{odd}");
        }
    }

    #[test]
    fn lists_what_can_be_installed() {
        let entry = |namespace: &str, name: &str| json!({ "namespace": namespace, "name": name, "displayName": "", "downloadCount": 7 });
        let answer = json!({ "extensions": [
            entry("a", "dusk"), entry("a", "file-icons"), entry("..", "x"), entry("a", "x/../y"),
        ]});
        let found = offers(&answer);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].title.as_str(), found[0].downloads), ("dusk", 7));
        assert_eq!(encoded("a b&c"), "a%20b%26c");
        assert!(offers(&Value::Null).is_empty());
    }
}
