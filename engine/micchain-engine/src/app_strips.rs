//! Every shared app plays through a channel of its own, so each has its own
//! levels, mute and effects. Files from when apps were grouped are split the
//! same way, each app starting out with what its group had.

use std::collections::HashSet;

use crate::channels::{ChannelPatch, Channels, DEFAULT_GROUP};
use crate::sounds::{AppAudio, TakenIn};

/// Shares an app at these levels, or changes them once it is shared. They are
/// in place before any of its sound arrives, so it never starts out loud.
pub fn share(
    channels: &Channels,
    apps: &AppAudio,
    exe: &str,
    name: Option<String>,
    (stream, monitor): (Option<f32>, Option<f32>),
) -> Result<(), String> {
    let exe = exe.trim().to_lowercase();
    // Known from here on, but not shared yet unless it already was.
    apps.set(&exe, name, None, None, None, None)?;
    let routes = apps.routes();
    let route = routes
        .iter()
        .find(|r| r.exe == exe)
        .ok_or("choose another app")?;
    let own = route.group.clone().filter(|id| {
        id != DEFAULT_GROUP
            && channels.has_group(id)
            && !routes
                .iter()
                .any(|r| r.enabled && r.exe != exe && r.group.as_ref() == Some(id))
    });
    let id = match own {
        Some(id) => id,
        None => make_room(channels, apps, &HashSet::new(), &route.name, None)?,
    };
    if !route.enabled {
        channels.hold_unseen(&id);
    }
    channels.set(ChannelPatch {
        id: id.clone(),
        stream,
        monitor,
        // Raising an app is asking to hear it.
        muted: (!route.enabled).then_some(false),
        ..ChannelPatch::default()
    })?;
    if !route.enabled || route.group.as_ref() != Some(&id) {
        apps.set(&exe, None, Some(true), None, Some(id), None)?;
    }
    Ok(())
}

/// A new channel, in place of one no shared app uses when there is no room.
fn make_room(
    channels: &Channels,
    apps: &AppAudio,
    owned: &HashSet<String>,
    name: &str,
    like: Option<&str>,
) -> Result<String, String> {
    channels.add_group(name, like).or_else(|error| {
        let routes = apps.routes();
        let kept = |id: &str| {
            routes
                .iter()
                .any(|r| r.enabled && r.group.as_deref() == Some(id))
        };
        let unused = channels
            .group_ids()
            .into_iter()
            .find(|id| id != DEFAULT_GROUP && !owned.contains(id) && !kept(id));
        let Some(unused) = unused else {
            return Err(error);
        };
        channels.remove_group(&unused)?;
        apps.forget_group(&unused);
        channels.add_group(name, like)
    })
}

/// Makes one app of those that were kept apart though one is only a part of
/// the other, such as Discord and its media engine (see `same_app`). What was
/// heard of them stays as loud.
pub fn merge(channels: &Channels, apps: &AppAudio) {
    for (part, main) in apps.helpers() {
        match apps.take_in(&part, &main) {
            TakenIn::Done => {}
            TakenIn::Renamed(id, name) => channels.rename_group(&id, &name),
            TakenIn::Merged(from, into, by) => channels.merge_group(&from, &into, by),
        }
    }
}

/// Gives each shared app that has none, or shares one, a channel of its own.
/// `inherit`: it starts out like the group it was in, not from scratch.
///
/// An app that is no longer shared leaves its channel behind, so sharing it
/// again brings its levels and effects back. Those channels go first when
/// there is no room; an app that then still has no channel plays through the
/// default one.
pub fn separate(channels: &Channels, apps: &AppAudio, inherit: bool) {
    let routes = apps.routes();
    let mut owned: HashSet<String> = HashSet::new();
    for route in routes.iter().filter(|r| r.enabled) {
        let group = route.group.as_deref();
        let there = group.filter(|id| *id != DEFAULT_GROUP && channels.has_group(id));
        if let Some(id) = there
            && owned.insert(id.to_owned())
        {
            let shared = routes
                .iter()
                .any(|r| r.enabled && r.exe != route.exe && r.group.as_deref() == group);
            if shared {
                // It keeps the group's channel, under its own name.
                channels.rename_group(id, &route.name);
            }
            continue;
        }
        let like = inherit.then(|| there.unwrap_or(DEFAULT_GROUP));
        match make_room(channels, apps, &owned, &route.name, like) {
            Ok(id) => {
                owned.insert(id.clone());
                if let Err(error) = apps.set(&route.exe, None, None, None, Some(id), None) {
                    crate::warn!("app channel: {error}");
                }
            }
            Err(error) => crate::warn!("app channel: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::app_output::AppOutput;
    use crate::channels::MAX_GROUPS;

    fn apps() -> AppAudio {
        AppAudio::open(None, AppOutput::open(None, None))
    }

    fn turn(apps: &AppAudio, exe: &str, on: bool, group: Option<&str>) {
        let group = group.map(str::to_owned);
        apps.set(exe, Some(exe.to_owned()), Some(on), None, group, None)
            .unwrap();
    }

    fn group_of(apps: &AppAudio, exe: &str) -> Option<String> {
        apps.routes().into_iter().find(|r| r.exe == exe)?.group
    }

    #[test]
    fn grouped_apps_each_get_a_channel_like_the_one_they_shared() {
        let (channels, apps) = (Channels::for_test(), apps());
        let group = channels.add_group("Games", None).unwrap();
        for id in [DEFAULT_GROUP, group.as_str()] {
            channels
                .set(ChannelPatch {
                    id: id.to_owned(),
                    stream: Some(0.4),
                    ..ChannelPatch::default()
                })
                .unwrap();
        }
        turn(&apps, "music-one.exe", true, None);
        turn(&apps, "game-one.exe", true, Some(&group));
        turn(&apps, "game-two.exe", true, Some(&group));
        separate(&channels, &apps, true);

        let ids: HashSet<_> = ["music-one.exe", "game-one.exe", "game-two.exe"]
            .map(|exe| group_of(&apps, exe).unwrap())
            .into();
        assert_eq!(ids.len(), 3);
        let list = channels.list();
        for id in &ids {
            let channel = list.iter().find(|c| &c.id == id).unwrap();
            assert!((channel.stream - 0.4).abs() < 1e-6, "{}", channel.name);
            assert_ne!(channel.name, "Games");
        }
        // Nothing left to do.
        separate(&channels, &apps, true);
        assert_eq!(channels.list().len(), list.len());
    }

    #[test]
    fn an_app_shared_again_gets_its_channel_back_while_there_is_room() {
        let (channels, apps) = (Channels::for_test(), apps());
        turn(&apps, "music-one.exe", true, None);
        separate(&channels, &apps, false);
        let first = group_of(&apps, "music-one.exe").unwrap();
        turn(&apps, "music-one.exe", false, None);
        separate(&channels, &apps, false);
        assert!(channels.has_group(&first));

        // The default channel takes one of the places.
        for n in 1..MAX_GROUPS {
            turn(&apps, &format!("app-{n}.exe"), true, None);
            separate(&channels, &apps, false);
        }
        assert!(
            group_of(&apps, "music-one.exe").is_none(),
            "its place was needed"
        );
        turn(&apps, "music-one.exe", true, None);
        separate(&channels, &apps, false);
        assert_eq!(group_of(&apps, "music-one.exe"), None, "no room left");
    }

    #[test]
    fn a_raised_app_starts_at_its_level_and_keeps_its_channel() {
        let (channels, apps) = (Channels::for_test(), apps());
        let level = |id: &str| {
            let list = channels.list();
            let c = list.iter().find(|c| c.id == id).unwrap();
            (c.stream, c.monitor, c.muted)
        };
        let name = || Some("Music".to_owned());
        share(
            &channels,
            &apps,
            "Music.exe",
            name(),
            (Some(0.1), Some(0.0)),
        )
        .unwrap();
        let id = group_of(&apps, "music.exe").unwrap();
        assert!(apps.routes()[0].enabled);
        assert_eq!(level(&id), (0.1, 0.0, false));

        // Only what is given changes.
        share(&channels, &apps, "music.exe", None, (None, Some(0.5))).unwrap();
        assert_eq!(level(&id), (0.1, 0.5, false));
        assert_eq!(apps.routes().len(), 1);

        // Shared again it is heard, at the new level and not the old one.
        channels
            .set(ChannelPatch {
                id: id.clone(),
                stream: Some(1.0),
                muted: Some(true),
                ..ChannelPatch::default()
            })
            .unwrap();
        turn(&apps, "music.exe", false, Some(&id));
        share(&channels, &apps, "music.exe", None, (Some(0.02), Some(0.0))).unwrap();
        assert_eq!(group_of(&apps, "music.exe").unwrap(), id);
        assert_eq!(level(&id), (0.02, 0.0, false));
    }

    #[test]
    fn a_helper_and_its_app_become_one() {
        let folder = std::env::temp_dir().join(format!("yap-merge-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("apps.json");
        let route = |exe: &str, group: &str, on: bool| {
            json!({ "exe": exe, "name": exe, "enabled": on, "gain": 1.0, "group": group,
                "path": format!(r"C:\Apps\Chat\{exe}") })
        };
        // Whether the app was shared as well, or only its helper.
        for both in [true, false] {
            let channels = Channels::for_test();
            let app = channels.add_group("Chat", None).unwrap();
            let helper = channels.add_group("Chat Helper", None).unwrap();
            let set = |id: &str, stream, monitor| {
                let (stream, monitor) = (Some(stream), Some(monitor));
                let id = id.to_owned();
                let patch = ChannelPatch {
                    id,
                    stream,
                    monitor,
                    ..ChannelPatch::default()
                };
                channels.set(patch).unwrap();
            };
            set(&app, 0.2, 0.6);
            set(&helper, 0.7, 0.1);
            let routes = json!([
                route("chat_media.exe", &helper, true),
                route("chat.exe", &app, both)
            ]);
            std::fs::write(&file, routes.to_string()).unwrap();
            let apps = AppAudio::open(Some(file.clone()), AppOutput::open(None, None));
            merge(&channels, &apps);

            let routes = apps.routes();
            assert_eq!(routes.len(), 1);
            assert_eq!(
                (routes[0].exe.as_str(), routes[0].enabled),
                ("chat.exe", true)
            );
            let own = routes[0].group.clone().unwrap();
            let list = channels.list();
            let strip = list.iter().find(|c| c.id == own).unwrap();
            // As loud as the louder one was.
            let levels = if both { (0.7, 0.6) } else { (0.7, 0.1) };
            assert_eq!((strip.stream, strip.monitor), levels);
            assert!(!strip.name.contains("Helper"));
            assert_eq!(channels.has_group(&helper), !both);
            // And it stays that way.
            assert!(apps.helpers().is_empty());
            let again = AppAudio::open(Some(file.clone()), AppOutput::open(None, None));
            assert_eq!(again.routes().len(), 1);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_app_without_room_is_not_shared() {
        let (channels, apps) = (Channels::for_test(), apps());
        let levels = (Some(0.5), Some(0.0));
        // The default channel takes one of the places.
        for n in 1..MAX_GROUPS {
            share(&channels, &apps, &format!("app-{n}.exe"), None, levels).unwrap();
        }
        assert!(share(&channels, &apps, "late.exe", None, levels).is_err());
        let late = apps.routes().into_iter().find(|r| r.exe == "late.exe");
        assert!(!late.unwrap().enabled);
    }
}
