//! VST3 factory inspection, run in a disposable child process (`--inspect-vst3`)
//! so a crashing or hanging module never takes down the UI or the live engine.
//! Inspection only reads class information; it creates no plugin instance.
use serde::Serialize;
use std::path::Path;
use vst3::Steinberg::*;

use crate::plugin_probe::{Apartment, Module, class_hex, text};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassInfo {
    pub id: String,
    pub name: String,
    pub category: String,
    /// VST3 sub-categories, such as `Fx|Dynamics` or `Instrument|Synth`.
    /// Empty when the factory does not report them.
    pub sub_categories: String,
    pub vendor: String,
    /// As the plugin writes it, such as `1.6.9.0`.
    pub version: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub path: String,
    pub vendor: String,
    pub classes: Vec<ClassInfo>,
    pub status: &'static str,
}

/// `canonicalize` returns verbatim `\\?\C:\...` paths. Some plugins check where
/// they were loaded from and reject that form (RC-20 shows a `"wrong binary
/// location`" dialog), so plain drive paths are used instead.
fn plain(path: std::path::PathBuf) -> std::path::PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => std::path::PathBuf::from(rest),
        _ => path,
    }
}

/// The module file inside a VST3 bundle, or `path` itself for a single file.
pub(crate) fn binary(path: &Path) -> Result<std::path::PathBuf, String> {
    if path.is_file() {
        return path.canonicalize().map(plain).map_err(|e| e.to_string());
    }
    let folder = path.join("Contents").join("x86_64-win");
    std::fs::read_dir(folder)
        .map_err(|e| e.to_string())?
        .flatten()
        .find(|e| {
            e.path()
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("vst3"))
        })
        .ok_or_else(|| "No Windows x64 VST3 module in bundle".to_string())?
        .path()
        .canonicalize()
        .map(plain)
        .map_err(|e| e.to_string())
}

/// Called only in --inspect-vst3 mode. A parent applies a deadline and can kill
/// a crashing/hanging module.
pub fn inspect(path: &Path) -> Result<Inspection, String> {
    let _apartment = Apartment::enter()?;
    let module = Module::load(path)?;
    let factory = module.factory.as_ref().ok_or("No plugin factory")?;
    // SAFETY: SDK factory calls into fixed-layout PODs; the module stays
    // loaded until `module` drops at the end of this function.
    unsafe {
        let mut info: PFactoryInfo = std::mem::zeroed();
        if factory.getFactoryInfo(&mut info) != kResultOk {
            return Err("Factory information unavailable".into());
        }
        let count = factory.countClasses();
        if !(0..=4096).contains(&count) {
            return Err("Invalid VST3 class count".into());
        }
        let factory2 = factory.cast::<IPluginFactory2>();
        let mut classes = Vec::new();
        for index in 0..count {
            let mut extended: PClassInfo2 = std::mem::zeroed();
            if let Some(factory2) = &factory2
                && factory2.getClassInfo2(index, &mut extended) == kResultOk
            {
                classes.push(ClassInfo {
                    id: class_hex(&extended.cid),
                    name: text(&extended.name),
                    category: text(&extended.category),
                    sub_categories: text(&extended.subCategories),
                    vendor: text(&extended.vendor),
                    version: text(&extended.version),
                });
                continue;
            }
            let mut class: PClassInfo = std::mem::zeroed();
            if factory.getClassInfo(index, &mut class) == kResultOk {
                classes.push(ClassInfo {
                    id: class_hex(&class.cid),
                    name: text(&class.name),
                    category: text(&class.category),
                    sub_categories: String::new(),
                    vendor: String::new(),
                    version: String::new(),
                });
            }
        }
        Ok(Inspection {
            path: path.display().to_string(),
            vendor: text(&info.vendor),
            classes,
            status: "factory inspected",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_paths_are_plain_drive_paths() {
        let module = binary(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("Cargo.toml")
                .as_path(),
        )
        .unwrap();
        assert!(
            !module.to_string_lossy().starts_with(r"\\?\"),
            "{}",
            module.display()
        );
        assert!(module.is_absolute());
        assert_eq!(
            plain(r"\\?\UNC\server\share\a.vst3".into()),
            Path::new(r"\\?\UNC\server\share\a.vst3")
        );
    }
}
