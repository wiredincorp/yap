//! Which programs are one app. Some apps play their sound from a program of
//! their own beside the one the user knows: Discord's calls come from
//! `discord_media.exe`, Steam's window from `steamwebhelper.exe`. To the user
//! these are Discord and Steam, so they are here too: one app, one strip.
//!
//! A program that an app merely opened, such as a game or a browser, is an
//! app of its own.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use micchain_core::apps::process_image;

use crate::processes::ProcessEntry;
use crate::sounds::{started, version_text};

/// Programs that only ever draw or play for the app that started them.
const HOSTED: [&str; 7] = [
    "msedgewebview2.exe",
    "qtwebengineprocess.exe",
    "cefsharp.browsersubprocess.exe",
    "obs-browser-page.exe",
    "epicwebhelper.exe",
    "eacefsubprocess.exe",
    "unrealcefsubprocess.exe",
];

/// Parts of Windows that start programs for others, and are no app.
const LAUNCHERS: [&str; 5] = [
    "explorer.exe",
    "svchost.exe",
    "services.exe",
    "sihost.exe",
    "runtimebroker.exe",
];

pub fn hosted(exe: &str) -> bool {
    HOSTED.contains(&exe)
}

/// The letters and digits of a program's name.
fn plain(exe: &str) -> String {
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    stem.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `part` has the name of `main` and more, such as "Steam" and
/// "SteamWebHelper". A letter more is another program, such as `pythonw.exe`
/// beside `python.exe`: each runs what the user starts with it.
fn named_after(part: &str, main: &str) -> bool {
    let (part, main) = (plain(part), plain(main));
    let main = main.trim_end_matches(|c: char| c.is_ascii_digit());
    main.len() >= 3 && part.strip_prefix(main).is_some_and(|more| more.len() >= 3)
}

/// The folder an app is installed in, without the one of its version:
/// updates put each into a new one.
fn home(path: &str) -> Vec<String> {
    let version = |name: &str| {
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        name.match_indices('.').any(|(at, _)| {
            digit(name[..at].chars().next_back()) && digit(name[at + 1..].chars().next())
        })
    };
    let mut folders: Vec<String> = path
        .to_lowercase()
        .split(['\\', '/'])
        .map(str::to_owned)
        .collect();
    folders.pop();
    while folders.last().is_some_and(|name| version(name)) {
        folders.pop();
    }
    folders
}

/// Whether the program at `part` is in the folder of the one at `main`. Steam
/// keeps other apps, the games, in its own.
fn installed_with(part: &str, main: &str) -> bool {
    let (part, main) = (home(part), home(main));
    main.len() > 1
        && part
            .strip_prefix(main.as_slice())
            .is_some_and(|rest| !rest.iter().any(|name| name == "steamapps"))
}

/// Whether the program at `part` belongs to the app at `main`: it is in its
/// folder, has its name and is from the same maker.
pub fn is_part(part: &str, main: &str) -> bool {
    let file = |path: &str| {
        let name = Path::new(path).file_name();
        name.map_or(String::new(), |name| name.to_string_lossy().into_owned())
    };
    if !named_after(&file(part), &file(main)) || !installed_with(part, main) {
        return false;
    }
    static KNOWN: Mutex<Option<HashMap<(String, String), bool>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    *known
        .get_or_insert_default()
        .entry((part.to_owned(), main.to_owned()))
        .or_insert_with(|| {
            let maker = |path| version_text(path, "CompanyName").filter(|name| !name.is_empty());
            match (maker(part), maker(main)) {
                (Some(part), Some(main)) => part == main,
                // One of them is gone, or does not say.
                _ => true,
            }
        })
}

/// Gives the processes that are a part of the app which started them that
/// app's name. Those in `kept` stay what they are.
pub(crate) fn fold(list: &mut [ProcessEntry], kept: &HashSet<String>) {
    fold_with(list, kept, |part, main| {
        match (process_image(part), process_image(main)) {
            (Some(part), Some(main)) => is_part(&part, &main),
            _ => false,
        }
    });
}

fn fold_with(
    list: &mut [ProcessEntry],
    kept: &HashSet<String>,
    is_part: impl Fn(u32, u32) -> bool,
) {
    let at: HashMap<u32, usize> = list.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    // The process each one is a part of.
    let owner = |index: usize| -> Option<usize> {
        let entry = &list[index];
        let mut above = index;
        // Bounded: a reused parent ID can make a loop.
        for _ in 0..64 {
            above = *at.get(&list[above].parent).filter(|up| **up != above)?;
            if list[above].exe != entry.exe {
                break;
            }
        }
        let main = &list[above];
        let part = if hosted(&entry.exe) {
            !kept.contains(&entry.exe) && !LAUNCHERS.contains(&main.exe.as_str())
        } else {
            named_after(&entry.exe, &main.exe) && is_part(entry.pid, main.pid)
        };
        // Its real parent may have ended and left its ID to a newer process.
        let older = || match (started(entry.pid), started(main.pid)) {
            (Some(part), Some(main)) => main <= part,
            _ => true,
        };
        (part && main.exe != entry.exe && older()).then_some(above)
    };
    let owners: Vec<Option<usize>> = (0..list.len()).map(owner).collect();
    for index in 0..list.len() {
        let mut top = index;
        for _ in 0..8 {
            match owners[top] {
                Some(up) => top = up,
                None => break,
            }
        }
        if top != index {
            let main = list[top].exe.clone();
            list[index].part = Some(std::mem::replace(&mut list[index].exe, main));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISCORD: &str = r"C:\Users\a\AppData\Local\Discord\app-1.0.9275\Discord.exe";
    const STEAM: &str = r"C:\Program Files (x86)\Steam\steam.exe";

    #[test]
    fn a_helper_is_a_part_of_its_app() {
        // Also from before or after an update.
        for folder in ["app-1.0.9275", "phoenix-2.0.101989"] {
            let media = format!(r"C:\Users\a\AppData\Local\Discord\{folder}\discord_media.exe");
            assert!(is_part(&media, DISCORD), "{media}");
            assert!(!is_part(DISCORD, &media));
        }
        let helper = r"C:\Program Files (x86)\Steam\bin\cef\cef.win64\steamwebhelper.exe";
        assert!(is_part(helper, STEAM));
    }

    #[test]
    fn other_apps_stay_apart() {
        let steam = r"C:\Program Files (x86)\Steam";
        for (part, main) in [
            // A game with the name of its shop.
            (
                &*format!(r"{steam}\steamapps\common\Dig\steamworld.exe"),
                STEAM,
            ),
            // The beta beside the app.
            (
                r"C:\Users\a\AppData\Local\DiscordPTB\app-1.0.1\DiscordPTB.exe",
                DISCORD,
            ),
            // Two apps of one suite.
            (r"C:\Office\EXCEL.EXE", r"C:\Office\OUTLOOK.EXE"),
            (r"C:\Python313\pythonw.exe", r"C:\Python313\python.exe"),
            (DISCORD, DISCORD),
            (r"C:\Discord\discord_media.exe", DISCORD),
        ] {
            assert!(!is_part(part, main), "{part}");
        }
    }

    #[test]
    fn processes_take_the_name_of_the_app_they_play_for() {
        // IDs no process has, so none is asked when it started.
        let entry = |pid: u32, parent: u32, exe: &str| ProcessEntry {
            pid: 0xFFFF_0000 + pid,
            parent: 0xFFFF_0000 + parent,
            exe: exe.to_owned(),
            part: None,
        };
        let list = || {
            vec![
                entry(1, 0, "explorer.exe"),
                entry(10, 1, "discord.exe"),
                entry(11, 10, "discord.exe"),
                entry(12, 11, "discord_media.exe"),
                entry(20, 1, "steam.exe"),
                entry(21, 20, "steamwebhelper.exe"),
                entry(22, 21, "steamwebhelper.exe"),
                entry(23, 20, "game.exe"),
                entry(30, 1, "teams.exe"),
                entry(31, 30, "msedgewebview2.exe"),
                entry(32, 31, "msedgewebview2.exe"),
                entry(33, 1, "msedgewebview2.exe"),
                // Started from a link in a chat.
                entry(40, 10, "chrome.exe"),
            ]
        };
        let names = |kept: &[&str]| {
            let mut list = list();
            let kept = kept.iter().map(|exe| (*exe).to_owned()).collect();
            fold_with(&mut list, &kept, |_, _| true);
            let names: Vec<String> = list.into_iter().map(|p| p.exe).collect();
            names.join(" ")
        };
        assert_eq!(
            names(&[]),
            "explorer.exe discord.exe discord.exe discord.exe steam.exe steam.exe steam.exe \
             game.exe teams.exe teams.exe teams.exe msedgewebview2.exe chrome.exe"
        );
        // One the user shared by itself stays by itself.
        assert!(names(&["msedgewebview2.exe"]).contains("teams.exe msedgewebview2.exe"));
    }
}
