//! Every shared app plays through a channel of its own, so each has its own
//! levels, mute and effects. Files from when apps were grouped are split the
//! same way, each app starting out with what its group had.

use std::collections::HashSet;

use crate::channels::{Channels, DEFAULT_GROUP};
use crate::sounds::AppAudio;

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
        let added = channels.add_group(&route.name, like).or_else(|error| {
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
            channels.add_group(&route.name, like)
        });
        match added {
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
    use super::*;
    use crate::app_output::AppOutput;
    use crate::channels::{ChannelPatch, MAX_GROUPS};

    fn apps() -> AppAudio {
        AppAudio::open(None, AppOutput::open(None, None))
    }

    fn share(apps: &AppAudio, exe: &str, on: bool, group: Option<&str>) {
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
        share(&apps, "music-one.exe", true, None);
        share(&apps, "game-one.exe", true, Some(&group));
        share(&apps, "game-two.exe", true, Some(&group));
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
        share(&apps, "music-one.exe", true, None);
        separate(&channels, &apps, false);
        let first = group_of(&apps, "music-one.exe").unwrap();
        share(&apps, "music-one.exe", false, None);
        separate(&channels, &apps, false);
        assert!(channels.has_group(&first));

        // The default channel takes one of the places.
        for n in 1..MAX_GROUPS {
            share(&apps, &format!("app-{n}.exe"), true, None);
            separate(&channels, &apps, false);
        }
        assert!(
            group_of(&apps, "music-one.exe").is_none(),
            "its place was needed"
        );
        share(&apps, "music-one.exe", true, None);
        separate(&channels, &apps, false);
        assert_eq!(group_of(&apps, "music-one.exe"), None, "no room left");
    }
}
