//! Local-only DJ reads and planning, on the shared bounded blocking reader.
use crate::listening_history::ListeningHistory;
use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use ytm_core::{
    discovery::{DiscoveryPlay, DiscoverySignals},
    dj::{Knobs, Planned, Signals},
    history::{organisation, smart::Snapshot},
};

#[derive(Clone, Debug)]
pub struct Request {
    pub source: Option<String>,
    pub knobs: Knobs,
    pub seed: u64,
    pub tail: Vec<String>,
    pub excluded: HashSet<String>,
    pub locked: BTreeMap<usize, Planned>,
    pub n: usize,
    pub target_s: Option<u32>,
    pub history_enabled: bool,
    pub cancel: Arc<AtomicBool>,
}
#[derive(Clone, Debug, Default)]
pub struct ResultView {
    pub built: bool,
    pub sources: Vec<(String, String)>,
    pub plan: Vec<Planned>,
    pub tags: Vec<(String, String)>,
    pub knobs: Knobs,
}
pub fn evaluate(
    snapshot: Snapshot,
    organisation: organisation::Snapshot,
    mut request: Request,
    now: i64,
) -> Result<ResultView, String> {
    let cancelled = || request.cancel.load(Ordering::Relaxed);
    if cancelled() {
        return Err("Planning cancelled".into());
    }
    let tags: BTreeMap<_, _> = organisation
        .tags
        .values()
        .flatten()
        .map(|tag| (tag.to_lowercase(), tag.clone()))
        .collect();
    request.knobs.normalize();
    request.knobs.pool_tags.retain(|key| tags.contains_key(key));
    request
        .knobs
        .preferred_tags
        .retain(|key| tags.contains_key(key));
    let sources = snapshot
        .definitions
        .iter()
        .filter(|d| d.rules.is_ok())
        .map(|d| (d.id.clone(), d.name.clone()))
        .collect();
    let mut pool = snapshot.tracks;
    if request.knobs.tag_pool {
        let playlists: HashSet<_> = organisation
            .tags
            .iter()
            .filter(|(_, tags)| {
                tags.iter()
                    .any(|tag| request.knobs.pool_tags.contains(&tag.to_lowercase()))
            })
            .map(|(id, _)| id)
            .collect();
        pool.retain(|track| track.playlists.iter().any(|id| playlists.contains(id)));
    } else if let Some(id) = &request.source {
        let rules = snapshot
            .definitions
            .iter()
            .find(|d| &d.id == id)
            .and_then(|d| d.rules.as_ref().ok())
            .ok_or("Selected smart playlist is unavailable")?;
        let matched = ytm_core::smart::evaluate(
            &pool,
            &snapshot.stats,
            rules,
            now,
            request.seed,
            snapshot.quality,
        )
        .map_err(|e| e.to_string())?;
        let ids: HashSet<_> = matched
            .matches
            .into_iter()
            .map(|m| m.track.video_id)
            .collect();
        pool.retain(|t| ids.contains(&t.metadata.video_id));
    }
    if cancelled() {
        return Err("Planning cancelled".into());
    }
    let discovery = DiscoverySignals::new(
        snapshot
            .stats
            .iter()
            .filter_map(|(id, s)| {
                Some((
                    id.clone(),
                    DiscoveryPlay {
                        plays: s.plays.min(u64::from(u32::MAX)) as u32,
                        last_played: s.last_played?,
                    },
                ))
            })
            .collect(),
        now,
    );
    let mut signals = Signals {
        target_s: request.target_s,
        discovery,
        stats: snapshot.stats,
        excluded: request.excluded,
        history_enabled: request.history_enabled,
        has_plays: snapshot.has_plays,
        ..Default::default()
    };
    let preferred: BTreeMap<_, _> = organisation
        .tags
        .iter()
        .filter_map(|(id, tags)| {
            tags.iter()
                .filter(|tag| request.knobs.preferred_tags.contains(&tag.to_lowercase()))
                .min()
                .map(|tag| (id, tag))
        })
        .collect();
    signals.boosted = pool
        .iter()
        .filter_map(|track| {
            track
                .playlists
                .iter()
                .filter_map(|id| preferred.get(id))
                .min()
                .map(|tag| (track.metadata.video_id.clone(), (*tag).clone()))
        })
        .collect();
    // A preview lock cannot keep a song outside the selected pool.
    let eligible: HashSet<_> = pool
        .iter()
        .take(25_000)
        .map(|p| p.metadata.video_id.as_str())
        .collect();
    signals.locked = request
        .locked
        .into_iter()
        .filter(|(i, p)| {
            *i < request.n
                && eligible.contains(p.track.video_id.as_str())
                && !signals.excluded.contains(&p.track.video_id)
        })
        .collect();
    let plan = ytm_core::dj::plan_cancellable(
        &pool,
        &signals,
        &request.knobs,
        request.seed,
        &request.tail,
        request.n,
        &request.cancel,
    );
    if cancelled() {
        return Err("Planning cancelled".into());
    }
    Ok(ResultView {
        built: snapshot.built,
        sources,
        plan,
        tags: tags.into_iter().collect(),
        knobs: request.knobs,
    })
}
impl ListeningHistory {
    pub async fn dj_read(
        &self,
        session: Option<u64>,
        account: String,
        request: Request,
    ) -> Result<ResultView, String> {
        self.read_snapshot(session, account, move |db, account| {
            if request.cancel.load(Ordering::Relaxed) {
                return Err("Planning cancelled".into());
            }
            let snapshot = db
                .smart_snapshot(account, request.history_enabled)
                .map_err(|_| "Smart DJ is unavailable. Retry.".to_owned())?;
            let organisation = db
                .organisation_snapshot(account)
                .map_err(|_| "Smart DJ is unavailable. Retry.".to_owned())?;
            evaluate(snapshot, organisation, request, ytm_core::now_unix())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::{
        history::{
            library::{IndexedTrack, Metadata},
            smart::Definition,
        },
        smart::{Condition, Node, SmartPlaylist},
    };
    fn request() -> Request {
        Request {
            source: None,
            knobs: Knobs::default(),
            seed: 0,
            tail: vec![],
            excluded: HashSet::new(),
            locked: BTreeMap::new(),
            n: 20,
            target_s: None,
            history_enabled: false,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
    #[test]
    fn indexed_artwork_and_account_history_reach_the_plan() {
        let snapshot = Snapshot {
            built: true,
            has_plays: true,
            tracks: vec![IndexedTrack {
                metadata: Metadata {
                    video_id: "00000000001".into(),
                    title: "Synthetic".into(),
                    artists: vec![],
                    album: None,
                    album_id: None,
                    duration_s: None,
                    thumbnail: Some("https://i.ytimg.com/vi/00000000001/default.jpg".into()),
                },
                liked: false,
                in_library_songs: true,
                playlists: vec![],
            }],
            ..Default::default()
        };
        let mut r = request();
        r.history_enabled = true;
        let result = evaluate(snapshot.clone(), Default::default(), r.clone(), 0).unwrap();
        assert_eq!(
            result.plan[0].track.thumbnail,
            snapshot.tracks[0].metadata.thumbnail
        );
        assert_eq!(result.plan[0].reason, "Rarely played");
        let result = evaluate(
            Snapshot {
                has_plays: false,
                ..snapshot
            },
            Default::default(),
            r,
            0,
        )
        .unwrap();
        assert_eq!(result.plan[0].reason, "From your library");
    }

    #[test]
    fn library_smart_pool_invalid_source_and_cancel() {
        let mut rules = SmartPlaylist::default();
        rules
            .root
            .items
            .push(Node::Condition(Condition::Liked { value: true }));
        let snapshot = Snapshot {
            built: true,
            definitions: vec![Definition {
                id: "local".into(),
                name: "Liked".into(),
                rules: Ok(rules),
            }],
            tracks: (0..12)
                .map(|i| IndexedTrack {
                    metadata: Metadata {
                        video_id: format!("{i:011}"),
                        title: format!("Song {i}"),
                        artists: vec![],
                        album: None,
                        album_id: None,
                        duration_s: None,
                        thumbnail: None,
                    },
                    liked: i % 2 == 0,
                    in_library_songs: true,
                    playlists: vec![],
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            evaluate(snapshot.clone(), Default::default(), request(), 0)
                .unwrap()
                .plan
                .len(),
            12
        );
        let mut r = request();
        r.source = Some("local".into());
        let result = evaluate(snapshot.clone(), Default::default(), r, 0).unwrap();
        assert_eq!(result.plan.len(), 6);
        assert_eq!(result.sources, vec![("local".into(), "Liked".into())]);
        let mut r = request();
        r.source = Some("local".into());
        let locked = snapshot.tracks[1].metadata.track();
        r.locked.insert(
            5,
            Planned {
                track: locked.clone(),
                reason: "From your library".into(),
            },
        );
        let result = evaluate(snapshot.clone(), Default::default(), r, 0).unwrap();
        assert_eq!(result.plan.len(), 6);
        assert!(!result.plan.iter().any(|p| p.track == locked));
        let mut r = request();
        r.source = Some("deleted".into());
        assert!(evaluate(snapshot.clone(), Default::default(), r, 0).is_err());
        let r = request();
        r.cancel.store(true, Ordering::Relaxed);
        assert!(evaluate(snapshot, Default::default(), r, 0).is_err());
    }
    #[test]
    fn tagged_pool_union_missing_tags_and_preference_boost() {
        let snapshot = Snapshot {
            built: true,
            tracks: [vec!["p1"], vec!["p1", "p2"], vec!["p2"], vec!["p3"]]
                .into_iter()
                .enumerate()
                .map(|(i, playlists)| IndexedTrack {
                    metadata: Metadata {
                        video_id: format!("{i:011}"),
                        title: format!("Song {i}"),
                        artists: vec![],
                        album: None,
                        album_id: None,
                        duration_s: None,
                        thumbnail: None,
                    },
                    liked: false,
                    in_library_songs: false,
                    playlists: playlists.into_iter().map(String::from).collect(),
                })
                .collect(),
            ..Default::default()
        };
        let organisation = organisation::Snapshot {
            tags: [
                ("p1", "Workout"),
                ("p2", "Calm"),
                ("p3", "Other"),
                ("not-indexed", "Unused"),
            ]
            .into_iter()
            .map(|(id, tag)| (id.into(), vec![tag.into()]))
            .collect(),
            ..Default::default()
        };
        let mut r = request();
        r.knobs.tag_pool = true;
        r.knobs.pool_tags = vec!["workout".into(), "calm".into(), "deleted".into()];
        let result = evaluate(snapshot.clone(), organisation.clone(), r.clone(), 0).unwrap();
        let ids: HashSet<_> = result
            .plan
            .iter()
            .map(|p| p.track.video_id.as_str())
            .collect();
        assert_eq!(
            ids,
            HashSet::from(["00000000000", "00000000001", "00000000002"])
        );
        assert_eq!(result.knobs.pool_tags, ["workout", "calm"]);
        for keys in [vec!["deleted".into()], vec!["unused".into()]] {
            r.knobs.pool_tags = keys;
            assert!(
                evaluate(snapshot.clone(), organisation.clone(), r.clone(), 0)
                    .unwrap()
                    .plan
                    .is_empty()
            );
        }
        r.knobs.tag_pool = false;
        r.knobs.preferred_tags = vec!["workout".into()];
        r.history_enabled = true;
        let result = evaluate(snapshot.clone(), organisation.clone(), r.clone(), 0).unwrap();
        assert_eq!(
            result.plan.len(),
            4,
            "Preference must never exclude other songs"
        );
        assert!(
            result
                .plan
                .iter()
                .filter(|p| p.track.video_id == "00000000000" || p.track.video_id == "00000000001")
                .all(|p| p.reason == "Tagged: Workout")
        );
        r.n = 1;
        let count = |preferred: bool| {
            (0..2000)
                .filter(|seed| {
                    let mut request = r.clone();
                    request.seed = *seed;
                    if !preferred {
                        request.knobs.preferred_tags.clear();
                    }
                    let id = evaluate(snapshot.clone(), organisation.clone(), request, 0)
                        .unwrap()
                        .plan[0]
                        .track
                        .video_id
                        .clone();
                    id == "00000000000" || id == "00000000001"
                })
                .count()
        };
        assert!(count(true) > count(false) + 100);
    }
    #[tokio::test]
    async fn shared_reader_fences_waiting_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.db");
        {
            let _ = ytm_core::history::HistoryDb::open(&path).unwrap();
        }
        let history = ListeningHistory::start(path);
        history.scope(Some(1)).await;
        history.resolve(1, "a".repeat(64)).await;
        assert!(
            !history
                .dj_read(Some(1), "a".repeat(64), request())
                .await
                .unwrap()
                .built
        );
        history
            .organisation_write(
                Some(1),
                "a".repeat(64),
                organisation::Write::Tags {
                    playlist_id: "PLsynthetic".into(),
                    tags: vec!["Workout".into()],
                },
            )
            .await
            .unwrap();
        let mut selected = request();
        selected.knobs.preferred_tags = vec!["workout".into(), "deleted".into()];
        let result = history
            .dj_read(Some(1), "a".repeat(64), selected)
            .await
            .unwrap();
        assert_eq!(result.tags, vec![("workout".into(), "Workout".into())]);
        assert_eq!(result.knobs.preferred_tags, ["workout"]);
        let permit = history.smart_reads.clone().acquire_owned().await.unwrap();
        let mut read = Box::pin(history.dj_read(Some(1), "a".repeat(64), request()));
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(read.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        history.scope(Some(2)).await;
        history.resolve(2, "b".repeat(64)).await;
        drop(permit);
        assert!(read.await.is_err());
        assert!(history.finish().await);
    }
}
