//! What a service decides about a preset or a name, apart from where it keeps
//! them. The one in memory and the one on Cloudflare (community-api, through
//! community/wasm) both ask this, so they can't come to disagree.

use serde_json::{Value, json};

use crate::package::{Package, TAGS};

/// Names nobody can take.
const RESERVED: [&str; 9] = [
    "yap",
    "admin",
    "administrator",
    "moderator",
    "mod",
    "official",
    "support",
    "staff",
    "wiredin",
];
/// Words that make a person look first.
const LOOK_AT: [&str; 6] = [
    "cracked",
    "keygen",
    "serial key",
    "license key",
    "warez",
    "torrent",
];

pub fn check_handle(handle: &str) -> Result<(), String> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    if !(3..=20).contains(&handle.len()) || !handle.chars().all(plain) {
        return Err("3 to 20 small letters, digits, - and _".into());
    }
    if RESERVED
        .iter()
        .any(|name| handle.split(['-', '_']).any(|part| part == *name))
    {
        return Err("That name is taken.".into());
    }
    Ok(())
}

/// Whether someone has to look at the text before others see it.
pub fn looks_odd(package: &Package) -> bool {
    let text = format!("{} {}", package.title, package.about).to_lowercase();
    LOOK_AT.iter().any(|word| text.contains(word))
}

/// The words of a search or of a preset: letters and digits, in lower case.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Checks a package and says all a service keeps about it.
pub fn examine(text: &str, creator: &str) -> Result<Value, String> {
    let mut package = Package::parse(text)?;
    // What a file says about its creator is not to be believed.
    package.creator = creator.to_owned();
    package.check()?;
    Ok(json!({
        "title": package.title,
        "titleKey": package.title.to_lowercase(),
        "about": package.about,
        "license": package.license,
        "tags": package.tags,
        "effects": package.kinds(),
        "plugins": package.plugins(),
        "tone": package.tone(),
        "fingerprint": package.fingerprint(),
        "odd": looks_odd(&package),
        "package": package.to_value().to_string(),
    }))
}

/// What the WebAssembly module answers: `{"ok": …}` or `{"error": "…"}`.
pub fn answer(question: &str) -> String {
    let question: Value = serde_json::from_str(question).unwrap_or_default();
    let text = |key: &str| question[key].as_str().unwrap_or_default();
    let result = match text("ask") {
        "package" => examine(text("package"), text("creator")),
        "handle" => check_handle(text("handle")).map(|()| Value::Null),
        "tag" if TAGS.contains(&text("tag")) => Ok(Value::Null),
        "tag" => Err("There is no such tag.".into()),
        "words" => Ok(json!(words(text("text")))),
        _ => Err("There is no such question.".into()),
    };
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error }),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::tests::package;

    #[test]
    fn handles_cannot_pose_as_someone() {
        for bad in [
            "",
            "ab",
            "Ann",
            "yap",
            "yap-support",
            "mod_x",
            "a b c",
            "ünï",
            &"a".repeat(21),
        ] {
            assert!(check_handle(bad).is_err(), "{bad}");
        }
        for good in ["ann", "yapper", "dj-model_3"] {
            assert!(check_handle(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn a_question_gets_everything_or_the_reason() {
        let mut package = package(json!([{ "kind": "gain", "gainDb": 1.0 }]));
        package["creator"] = json!("somebody-else");
        let ask = |package: &Value| -> Value {
            let question =
                json!({ "ask": "package", "package": package.to_string(), "creator": "ann" });
            serde_json::from_str(&answer(&question.to_string())).unwrap()
        };
        let good = ask(&package);
        assert_eq!(good["ok"]["titleKey"], "night radio");
        assert_eq!(good["ok"]["odd"], false);
        let kept: Value = serde_json::from_str(good["ok"]["package"].as_str().unwrap()).unwrap();
        assert_eq!(kept["creator"], "ann");
        package["chain"]["effects"][0]["path"] = json!("C:\\x.exe");
        assert!(ask(&package)["error"].as_str().unwrap().contains("path"));
        assert_eq!(answer(r#"{"ask":"tag","tag":"warm"}"#), r#"{"ok":null}"#);
        assert!(answer(r#"{"ask":"tag","tag":"x"}"#).contains("error"));
        assert!(answer("nonsense").contains("error"));
    }
}
