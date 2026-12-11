use super::*;
use crate::vm::filter::{self, MAX_PAGES, MAX_ROWS};

type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;

fn loaded(ids: &[&str], cursor: Option<&str>) -> Model {
    let (mut m, _) = model_for_test();
    m.page = PageState::loading(Route::Playlist("PLfilter".into()));
    let mut data = playlist("PLfilter", ids);
    if let PageData::Playlist(p) = &mut data {
        p.cursor = cursor.map(str::to_owned);
    }
    m.page_result(m.seq, m.page.route.clone(), Ok(data));
    m
}

fn more(id: &str, cursor: Option<&str>) -> PageData {
    PageData::More(MorePage {
        entries: vec![PlaylistEntry {
            track: track(id),
            set_video_id: Some(format!("set-{id}")),
        }],
        items: vec![],
        shelves: vec![],
        cursor: cursor.map(str::to_owned),
    })
}

fn apply_filter(m: &mut Model, text: &str) {
    m.command(UiCommand::FilterEdited(text.into(), m.seq));
    if let Some(task) = m.filter.debounce.take() {
        task.abort();
    }
    m.filter_due(m.filter.edit);
}

async fn next(m: &mut Model) {
    let event = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
        .await
        .unwrap()
        .unwrap();
    m.internal(event);
}

fn view(m: &Model) -> filter::View {
    m.filter_view(&m.flat())
}

#[tokio::test]
async fn filter_counts_and_all_row_actions_use_underlying_indices() {
    let mut m = loaded(&["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"], None);
    apply_filter(&mut m, "bbb");
    assert_eq!(view(&m).status, "1 of 3 songs");
    assert_eq!(m.flat().len(), 2, "header survives filtering");
    let (row, place) = m.row_at(1, None).unwrap();
    assert_eq!(row.id, "bbbbbbbbbbb");
    assert_eq!(place, Some((1, 1)));
    m.likes.set("bbbbbbbbbbb", false);
    m.command(UiCommand::Activate {
        generation: m.generation,
        row: 1,
        card: None,
    });
    let play = m.player.commands.lock().unwrap()[0].clone();
    assert!(
        play.contains("start: 1") && play.contains("aaaaaaaaaaa") && play.contains("ccccccccccc")
    );
    m.command(UiCommand::HeaderAction(0, m.generation));
    let header = m.player.commands.lock().unwrap()[1].clone();
    assert!(
        header.contains("start: 0")
            && header.contains("aaaaaaaaaaa")
            && header.contains("ccccccccccc")
    );
    for action in ["like", "remove-from-playlist"] {
        m.command(UiCommand::Menu {
            generation: m.generation,
            row: 1,
            card: None,
            action: action.into(),
        });
    }
    tokio::task::yield_now().await;
    assert!(m.browse.calls().contains(&"like:bbbbbbbbbbb:true".into()));
    assert!(
        m.browse
            .calls()
            .contains(&"remove:PLfilter:bbbbbbbbbbb:set-bbbbbbbbbbb".into())
    );
    assert_eq!(m.likes.get("bbbbbbbbbbb"), Some(true));
    m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
        entry: 1,
        track: track("bbbbbbbbbbb"),
        suggested: false,
            dj: false,
    })));
    m.render_page();
    let page = m.ui.pages().pop().unwrap();
    assert_eq!(page.playing.as_deref(), Some("bbbbbbbbbbb"));
    assert!(page.liked.contains("bbbbbbbbbbb"));
    for (action, expected) in [
        ("go-album", Route::Album("MPREfilter".into())),
        ("go-artist", Route::Artist("UCfilter".into())),
    ] {
        let mut m = loaded(&["aaaaaaaaaaa", "bbbbbbbbbbb"], None);
        let Section::Rows { rows, .. } = &mut m.page.sections[1] else {
            panic!()
        };
        rows[1].album_id = Some("MPREfilter".into());
        rows[1].artist_id = Some("UCfilter".into());
        apply_filter(&mut m, "bbb");
        m.command(UiCommand::Menu {
            generation: m.generation,
            row: 1,
            card: None,
            action: action.into(),
        });
        assert_eq!(m.page.route, expected);
    }
}

#[tokio::test]
async fn filter_auto_load_is_sequential_and_keeps_loaded_rows() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    let gate = m
        .browse
        .gated("more:c1", || Ok(more("bbbbbbbbbbb", Some("c2"))));
    m.browse.reply("more:c2", || Ok(more("ccccccccccc", None)));
    apply_filter(&mut m, "bbb");
    assert_eq!(view(&m).status, "Searching… 1 songs loaded so far");
    tokio::task::yield_now().await;
    m.command(UiCommand::NearEnd(m.generation));
    assert_eq!(m.browse.calls(), ["more:c1"]);
    gate.send(()).unwrap();
    next(&mut m).await;
    assert_eq!(filter::count(&m.page.sections), 2);
    next(&mut m).await;
    assert_eq!(view(&m).status, "1 of 3 songs");
    assert_eq!(m.browse.calls(), ["more:c1", "more:c2"]);
    apply_filter(&mut m, "");
    assert_eq!(m.flat().len(), 4);
    apply_filter(&mut m, "missing");
    assert_eq!(view(&m).status, "No songs match \"missing\"");
}

#[tokio::test]
async fn filter_error_retry_and_expired_sign_in() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    m.health.signed_in = true;
    m.browse
        .reply("more:c1", || Ok(more("bbbbbbbbbbb", Some("c2"))));
    m.browse.reply("more:c2", || Err(BrowseError::SignedOut));
    m.browse.reply("more:c2", || Ok(more("ccccccccccc", None)));
    apply_filter(&mut m, "bbb");
    next(&mut m).await;
    next(&mut m).await;
    assert_eq!(
        view(&m).status,
        "Showing matches from the first 2 songs. The rest couldn't be loaded."
    );
    assert!(view(&m).retry);
    assert_eq!(m.page.requested.as_deref(), Some("c2"));
    assert!(m.health.session_expired);
    assert!(m.ui.last_banner().flatten().is_some());
    m.command(UiCommand::NearEnd(m.generation));
    m.render_page();
    assert_eq!(m.browse.calls(), ["more:c1", "more:c2"]);
    m.command(UiCommand::FilterRetry(m.seq));
    next(&mut m).await;
    assert_eq!(view(&m).status, "1 of 3 songs");
    assert!(!view(&m).retry);
    assert_eq!(m.browse.calls(), ["more:c1", "more:c2", "more:c2"]);
}

#[tokio::test]
async fn filter_caps_total_pages_and_rows_even_on_last_page() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    for page in 1..=MAX_PAGES {
        m.browse.reply(&format!("more:c{page}"), move || {
            Ok(more("bbbbbbbbbbb", Some(&format!("c{}", page + 1))))
        });
    }
    apply_filter(&mut m, "bbb");
    for _ in 1..MAX_PAGES {
        next(&mut m).await;
    }
    assert_eq!(m.browse.calls().len(), MAX_PAGES - 1);
    assert_eq!(filter::count(&m.page.sections), MAX_PAGES);
    assert!(
        view(&m)
            .status
            .starts_with("Showing matches from the first 50 songs.")
    );
    assert!(!view(&m).retry);
    apply_filter(&mut m, "");
    apply_filter(&mut m, "aaa");
    assert!(
        m.filter.task.is_none(),
        "clearing does not reset the visit's budget"
    );

    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    m.browse.reply("more:c1", || {
        let PageData::More(mut p) = more("bbbbbbbbbbb", None) else {
            unreachable!()
        };
        p.entries = vec![p.entries[0].clone(); MAX_ROWS];
        Ok(PageData::More(p))
    });
    apply_filter(&mut m, "bbb");
    next(&mut m).await;
    assert_eq!(filter::count(&m.page.sections), MAX_ROWS);
    assert!(
        view(&m)
            .status
            .starts_with("Showing matches from the first 5,000 songs.")
    );
    assert!(!view(&m).retry);
}

#[tokio::test]
async fn filter_clear_navigation_account_and_epoch_drop_late_completion() {
    for stop in ["clear", "navigate", "account", "epoch"] {
        let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
        let _gate = m
            .browse
            .gated("more:c1", || Ok(more("bbbbbbbbbbb", Some("c2"))));
        apply_filter(&mut m, "bbb");
        tokio::task::yield_now().await;
        let (epoch, seq, ticket) = (m.epoch, m.seq, m.filter.ticket);
        match stop {
            "clear" => m.filter_edited(""),
            "navigate" => m.open(Route::Album("MPREnew".into()), Open::Push),
            "account" => m.after_account_change(),
            "epoch" => m.epoch += 1,
            _ => unreachable!(),
        }
        let before = m.page.sections.clone();
        let PageData::More(result) = more("bbbbbbbbbbb", Some("c2")) else {
            unreachable!()
        };
        m.internal(Internal::More {
            epoch,
            seq,
            ticket,
            progress: 0,
            cursor: "c1".into(),
            result: Ok(result),
        });
        assert_eq!(m.page.sections, before, "{stop}");
        assert_eq!(m.browse.calls(), ["more:c1"], "{stop}");
        if stop != "epoch" {
            assert!(!m.filter.active());
            assert!(m.filter.task.is_none());
        }
        if stop == "clear" {
            assert_eq!(filter::count(&m.page.sections), 1);
            assert!(m.page.requested.is_none());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn filter_debounces_only_latest_edit_and_blocks_scroll_immediately() {
    let mut m = loaded(&["aaaaaaaaaaa", "bbbbbbbbbbb"], Some("c1"));
    m.filter_edited("aaa");
    tokio::task::yield_now().await;
    let generation = m.generation;
    tokio::time::advance(Duration::from_millis(100)).await;
    m.filter_edited("bbb");
    tokio::task::yield_now().await;
    m.command(UiCommand::NearEnd(m.generation));
    tokio::time::advance(Duration::from_millis(149)).await;
    tokio::task::yield_now().await;
    assert!(m.internal_rx.try_recv().is_err());
    assert_eq!(m.generation, generation);
    assert!(m.browse.calls().is_empty());
    tokio::time::advance(Duration::from_millis(1)).await;
    next(&mut m).await;
    assert_eq!(m.filter.query, "bbb");
    assert_eq!(m.generation, generation + 1);
    assert_eq!(m.row_at(1, None).unwrap().0.id, "bbbbbbbbbbb");
}

#[tokio::test]
async fn filter_only_available_on_assigned_routes_and_clears_on_navigation() {
    let yes = [
        Route::Playlist("PLx".into()),
        Route::Album("MPREa".into()),
        Route::Library(LibraryTab::Liked),
        Route::Library(LibraryTab::Songs),
        Route::Library(LibraryTab::Playlists),
        Route::SmartPlaylist("local".into()),
    ];
    let no = [
        Route::Home,
        Route::Search {
            query: "x".into(),
            filter: None,
        },
        Route::Artist("UCx".into()),
        Route::Shelf {
            id: "x".into(),
            params: None,
            title: "shelf".into(),
        },
        Route::Settings,
        Route::PlaylistFolder("local".into()),
        Route::Library(LibraryTab::Albums),
        Route::Library(LibraryTab::Artists),
        Route::Library(LibraryTab::History),
        Route::Library(LibraryTab::Smart),
        Route::SmartPlaylistEdit(None),
    ];
    for route in yes {
        assert!(!filter::label(&route).is_empty());
    }
    for route in no {
        let mut m = loaded(&["aaaaaaaaaaa"], None);
        m.page.route = route;
        assert!(view(&m).label.is_empty());
        m.filter_edited("aaa");
        assert!(!m.filter.active());
    }
    let mut m = loaded(&["aaaaaaaaaaa"], None);
    apply_filter(&mut m, "aaa");
    m.open(Route::Album("MPREa".into()), Open::Push);
    assert!(!m.filter.active());
    assert!(m.filter.query.is_empty());
    assert!(
        m.ui.all()
            .iter()
            .any(|u| matches!(u, UiUpdate::FilterReset))
    );
}

#[tokio::test]
async fn filter_edits_survive_row_rebuilds_but_not_a_new_visit() {
    let mut m = loaded(&["aaaaaaaaaaa", "bbbbbbbbbbb"], None);
    let visit = m.seq;
    m.render_page();
    m.render_page();
    m.command(UiCommand::FilterEdited("bbb".into(), visit));
    assert_eq!(m.filter.text, "bbb");
    m.open(Route::Album("MPREnew".into()), Open::Push);
    m.command(UiCommand::FilterEdited("old input".into(), visit));
    assert!(m.filter.text.is_empty());
}

#[tokio::test]
async fn filter_album_library_and_smart_track_rows() {
    for route in [
        Route::Album("MPREfilter".into()),
        Route::Library(LibraryTab::Liked),
        Route::Library(LibraryTab::Songs),
        Route::SmartPlaylist("local".into()),
    ] {
        let mut m = loaded(&["aaaaaaaaaaa", "bbbbbbbbbbb"], None);
        m.page.route = route.clone();
        if matches!(route, Route::Album(_)) {
            m.page_result(
                m.seq,
                route.clone(),
                Ok(album("MPREfilter", "Synthetic Album")),
            );
            apply_filter(&mut m, "synthetic album");
            assert_eq!(view(&m).status, "1 of 1 songs");
        } else {
            apply_filter(&mut m, "bbb");
            assert_eq!(view(&m).status, "1 of 2 songs");
        }
        assert!(!view(&m).label.is_empty());
    }
}

#[tokio::test]
async fn filter_adopts_scroll_request_and_reports_cursor_expiry_without_reload() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    let release = m
        .browse
        .gated("more:c1", || Err(BrowseError::CursorExpired));
    m.near_end();
    tokio::task::yield_now().await;
    apply_filter(&mut m, "aaa");
    assert!(
        m.filter.task.is_some(),
        "adopted scroll request has cancellable ownership"
    );
    release.send(()).unwrap();
    next(&mut m).await;
    assert!(view(&m).retry);
    assert!(view(&m).status.starts_with("Showing matches"));
    assert_eq!(filter::count(&m.page.sections), 1);
    assert_eq!(m.browse.calls(), ["more:c1"]);
}

#[tokio::test]
async fn filter_retry_refreshes_an_offline_page_without_claiming_completeness() {
    let mut m = loaded(&["aaaaaaaaaaa"], None);
    m.page_result(
        m.seq,
        m.page.route.clone(),
        Err(BrowseError::Bridge(BridgeError::Down)),
    );
    apply_filter(&mut m, "aaa");
    assert!(view(&m).retry);
    assert!(view(&m).status.starts_with("Showing matches"));
    let key = format!(
        "page:{}",
        PageRequest::Playlist("PLfilter".into()).cache_key()
    );
    m.browse.reply(&key, || {
        Ok(playlist("PLfilter", &["aaaaaaaaaaa", "bbbbbbbbbbb"]))
    });
    m.command(UiCommand::FilterRetry(m.seq));
    assert_eq!(view(&m).visit, m.seq);
    next(&mut m).await;
    assert_eq!(view(&m).status, "1 of 2 songs");
    assert!(!view(&m).retry);
}

#[tokio::test]
async fn audit51_clear_cancels_an_adopted_scroll_request() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    let release = m
        .browse
        .gated("more:c1", || Ok(more("bbbbbbbbbbb", Some("c2"))));
    m.near_end();
    tokio::task::yield_now().await;
    apply_filter(&mut m, "bbb");
    apply_filter(&mut m, "");
    tokio::task::yield_now().await;
    let accepted = release.send(()).is_ok();
    if accepted {
        next(&mut m).await;
    }
    eprintln!(
        "adopted request still alive after clear={accepted}; loaded={}",
        filter::count(&m.page.sections)
    );
    assert_eq!(
        filter::count(&m.page.sections),
        1,
        "late adopted completion must be dropped after clear"
    );
    assert!(
        !accepted,
        "filter-clear must cancel adopted request ownership"
    );
}

#[tokio::test]
async fn audit51_retyping_does_not_accept_an_old_adopted_completion() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    m.health.signed_in = true;
    let release = m.browse.gated("more:c1", || Err(BrowseError::SignedOut));
    m.near_end();
    tokio::task::yield_now().await;
    apply_filter(&mut m, "aaa");
    release.send(()).unwrap();
    // Hold an already-queued completion: aborting its finished task cannot remove this event.
    let stale = m.internal_rx.recv().await.unwrap();
    apply_filter(&mut m, "");
    let current = m.browse.gated("more:c1", || Ok(more("bbbbbbbbbbb", None)));
    apply_filter(&mut m, "bbb");
    m.internal(stale);
    assert!(
        !m.health.session_expired,
        "old adopted error must not change current visit health"
    );
    assert!(
        m.filter.task.is_some(),
        "old completion cannot release the new task"
    );
    current.send(()).unwrap();
    next(&mut m).await;
    assert_eq!(view(&m).status, "1 of 2 songs");
}

#[tokio::test]
async fn audit51_no_repeat_cursor_when_provider_cycles() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    m.browse
        .reply("more:c1", || Ok(more("bbbbbbbbbbb", Some("c2"))));
    m.browse
        .reply("more:c2", || Ok(more("ccccccccccc", Some("c1"))));
    m.browse.reply("more:c1", || Ok(more("bbbbbbbbbbb", None)));
    apply_filter(&mut m, "bbb");
    next(&mut m).await;
    next(&mut m).await;
    tokio::task::yield_now().await;
    if m.filter.task.is_some() {
        next(&mut m).await;
    }
    eprintln!(
        "cursor cycle requests={:?}; status={}",
        m.browse.calls(),
        view(&m).status
    );
    assert_eq!(
        m.browse.calls(),
        ["more:c1", "more:c2"],
        "a successful cursor cannot be fetched twice without Retry"
    );
    assert!(view(&m).status.starts_with("Showing matches"));
}

#[tokio::test]
async fn audit51_clear_restores_unfiltered_manual_paging_after_cap() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    for page in 1..MAX_PAGES {
        m.browse.reply(&format!("more:c{page}"), move || {
            Ok(more("bbbbbbbbbbb", Some(&format!("c{}", page + 1))))
        });
    }
    apply_filter(&mut m, "aaa");
    for _ in 1..MAX_PAGES {
        next(&mut m).await;
    }
    assert_eq!(m.filter.pages, MAX_PAGES);
    assert_eq!(m.browse.calls().len(), MAX_PAGES - 1);
    assert!(m.filter.capped);
    apply_filter(&mut m, "");
    let cursor = format!("c{MAX_PAGES}");
    let request = format!("more:{cursor}");
    m.browse.reply(&request, || Ok(more("ccccccccccc", None)));
    m.command(UiCommand::NearEnd(m.generation));
    tokio::task::yield_now().await;
    eprintln!(
        "cleared status={:?}; cursor={:?}; requests={}; requested next cursor={}",
        view(&m).status,
        m.page.cursor,
        m.browse.calls().len(),
        m.browse.calls().contains(&request)
    );
    assert_eq!(
        m.browse.calls().last(),
        Some(&request),
        "automatic budget must not disable normal unfiltered scroll paging"
    );
}

#[tokio::test]
async fn filter_clear_drops_queued_adopted_success_and_releases_cursor() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    m.browse.reply("more:c1", || Ok(more("bbbbbbbbbbb", None)));
    m.near_end();
    apply_filter(&mut m, "bbb");
    let stale = m.internal_rx.recv().await.unwrap();
    apply_filter(&mut m, "");
    m.internal(stale);
    assert_eq!(filter::count(&m.page.sections), 1);
    assert!(m.page.requested.is_none());
    m.browse.reply("more:c1", || Ok(more("ccccccccccc", None)));
    m.near_end();
    next(&mut m).await;
    assert_eq!(m.browse.calls(), ["more:c1", "more:c1"]);
    assert_eq!(filter::count(&m.page.sections), 2);
    assert_eq!(m.row_at(2, None).unwrap().0.id, "ccccccccccc");
}

#[tokio::test]
async fn filter_truncated_page_stays_partial_after_clear_and_manual_paging() {
    for terminal in [false, true] {
        let mut m = loaded(&vec!["aaaaaaaaaaa"; MAX_ROWS - 1], Some("c1"));
        m.browse.reply("more:c1", move || {
            let PageData::More(mut page) =
                more("bbbbbbbbbbb", if terminal { None } else { Some("c2") })
            else {
                unreachable!()
            };
            page.entries.push(page.entries[0].clone());
            Ok(PageData::More(page))
        });
        apply_filter(&mut m, "bbb");
        next(&mut m).await;
        assert_eq!(filter::count(&m.page.sections), MAX_ROWS);
        apply_filter(&mut m, "");
        assert_eq!(
            view(&m).status,
            "Showing matches from the first 5,000 songs. The rest couldn't be loaded."
        );
        assert!(!view(&m).retry);
        if !terminal {
            m.browse.reply("more:c2", || Ok(more("ccccccccccc", None)));
            m.near_end();
            next(&mut m).await;
            assert_eq!(filter::count(&m.page.sections), MAX_ROWS + 1);
            assert_eq!(
                view(&m).status,
                "Showing matches from the first 5,001 songs. The rest couldn't be loaded."
            );
        }
        apply_filter(&mut m, "aaa");
        assert!(view(&m).status.starts_with("Showing matches"));
        assert!(!view(&m).retry);
        assert!(m.filter.task.is_none());
    }
}

#[tokio::test]
async fn scroll_cursor_cycles_stop_without_removing_intentional_duplicates() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    m.browse
        .reply("more:c1", || Ok(more("aaaaaaaaaaa", Some("c2"))));
    m.browse
        .reply("more:c2", || Ok(more("aaaaaaaaaaa", Some("c1"))));
    for _ in 0..2 {
        m.near_end();
        next(&mut m).await;
    }
    m.near_end();
    tokio::task::yield_now().await;
    assert_eq!(m.browse.calls(), ["more:c1", "more:c2"]);
    assert_eq!(
        filter::count(&m.page.sections),
        3,
        "intentional duplicate tracks stay"
    );
    assert!(view(&m).status.starts_with("Showing matches"));
    apply_filter(&mut m, "aaa");
    assert!(view(&m).status.starts_with("Showing matches"));
    assert!(!view(&m).retry);
    m.filter_retry();
    assert!(m.filter.task.is_none());
}

#[tokio::test]
async fn filter_status_formats_loading_matched_and_partial_counts() {
    let mut m = loaded(&vec!["aaaaaaaaaaa"; 1352], Some("c1"));
    let _gate = m.browse.gated("more:c1", || Ok(more("bbbbbbbbbbb", None)));
    apply_filter(&mut m, "aaa");
    assert_eq!(view(&m).status, "Searching… 1,352 songs loaded so far");
    m.cancel_filter_load();
    m.page.cursor = None;
    assert_eq!(view(&m).status, "1,352 of 1,352 songs");
    m.filter.capped = true;
    assert_eq!(
        view(&m).status,
        "Showing matches from the first 1,352 songs. The rest couldn't be loaded."
    );
}

#[tokio::test]
async fn filtered_continuations_and_retries_keep_the_visit() {
    let mut m = loaded(&["aaaaaaaaaaa"], Some("c1"));
    m.browse
        .reply("more:c1", || Ok(more("bbbbbbbbbbb", Some("c2"))));
    // "more:c2" fails first (no scripted reply), then succeeds on retry.
    let before = m.ui.pages().last().unwrap().visit;
    apply_filter(&mut m, "zzz");
    let visit = m.ui.pages().last().unwrap().visit;
    assert!(visit > before, "an explicit filter change starts a visit");
    let from = m.ui.pages().len();
    next(&mut m).await; // c1 arrives
    next(&mut m).await; // c2 fails
    assert!(m.filter.failed);
    m.browse.reply("more:c2", || Ok(more("zzzzzzzzzzz", None)));
    m.command(UiCommand::FilterRetry(m.seq));
    next(&mut m).await; // c2 arrives
    let pages = m.ui.pages().split_off(from);
    assert!(pages.len() >= 3, "{}", pages.len());
    let visits: Vec<u64> = pages.iter().map(|p| p.visit).collect();
    assert!(visits.iter().all(|v| *v == visit), "{visit}: {visits:?}");
    assert_eq!(view(&m).status, "1 of 3 songs");
}

#[tokio::test]
async fn audit_r2_reload_overlap_preserves_new_cursor_reservation() {
    let mut m=loaded(&["aaaaaaaaaaa"],Some("c1"));
    let page_key=format!("page:{}",PageRequest::Playlist("PLfilter".into()).cache_key());
    let reload=m.browse.gated(&page_key,|| {
        let mut data=playlist("PLfilter",&["aaaaaaaaaaa"]);
        if let PageData::Playlist(p)=&mut data {p.cursor=Some("c1".into());}
        Ok(data)
    });
    let _first=m.browse.gated("more:c1",||Ok(more("bbbbbbbbbbb",None)));
    let _second=m.browse.gated("more:c1",||Ok(more("ccccccccccc",None)));
    let _third=m.browse.gated("more:c1",||Ok(more("ddddddddddd",None)));
    m.command(UiCommand::Retry);
    m.command(UiCommand::NearEnd(m.generation));
    tokio::task::yield_now().await;
    reload.send(()).unwrap();next(&mut m).await;
    assert!(m.filter.task.is_some(),"continuation overlaps the completing reload");
    m.command(UiCommand::NearEnd(m.generation));tokio::task::yield_now().await;
    let reserved=m.page.requested.clone();
    let before=m.browse.calls().iter().filter(|c|c.as_str()=="more:c1").count();
    assert_eq!(before, 2, "the reload permits exactly one replacement continuation");
    m.command(UiCommand::NearEnd(m.generation));tokio::task::yield_now().await;
    let after=m.browse.calls().iter().filter(|c|c.as_str()=="more:c1").count();
    println!("cursor reservation after restart={reserved:?}; more calls before/after repeated NearEnd={before}/{after}");
    assert_eq!(after,before,"repeated near-end must not cancel and re-request an already running cursor");
    assert_eq!(reserved.as_deref(),Some("c1"));
}

// P114A-R3-001: shared runtime continuation acceptance must match base 6c0adee (Slint unchanged).
#[tokio::test]
async fn fix_round3_queued_reload_continuation_keeps_base_observable_result() {
    let mut m=loaded(&["aaaaaaaaaaa"],Some("c1"));
    let page_key=format!("page:{}",PageRequest::Playlist("PLfilter".into()).cache_key());
    let reload=m.browse.gated(&page_key,|| {
        let mut data=playlist("PLfilter",&["aaaaaaaaaaa"]);
        if let PageData::Playlist(p)=&mut data {p.cursor=Some("c1".into());} Ok(data)
    });
    let first=m.browse.gated("more:c1",||Ok(more("bbbbbbbbbbb",None)));
    let _second=m.browse.gated("more:c1",||Ok(more("ccccccccccc",None)));
    m.command(UiCommand::Retry);m.command(UiCommand::NearEnd(m.generation));
    tokio::task::yield_now().await;
    reload.send(()).unwrap();next(&mut m).await;
    // The old request has completed; its message is queued before the replacement command arrives.
    first.send(()).unwrap();
    let queued=tokio::time::timeout(Duration::from_secs(2),m.internal_rx.recv()).await.unwrap().unwrap();
    let before=m.ui.all().len();
    m.command(UiCommand::NearEnd(m.generation));tokio::task::yield_now().await;
    assert_eq!(m.page.requested.as_deref(),Some("c1"));
    m.internal(queued);
    let rows:Vec<_>=m.flat().iter().filter_map(|r|if let FlatRow::Row{row,..}=r{Some(row.id.clone())}else{None}).collect();
    let appended=m.ui.all()[before..].iter().any(|u|matches!(u,UiUpdate::Append{..}));
    println!("queued completion: rows={rows:?} appended={appended} calls={:?} reserved={:?}",m.browse.calls(),m.page.requested);
    assert!(appended,"base accepts this same-epoch/same-seq completion; Slint must receive the same append without waiting for a second response");
    assert!(rows.iter().any(|id|id=="bbbbbbbbbbb"));
}

#[tokio::test]
async fn fix_round3_reload_filter_and_stale_completion_matrix() {
    for mode in ["repeat","filter","clear","retry","navigate"] {
        let mut m=loaded(&["aaaaaaaaaaa"],Some("c1"));
        let page_key=format!("page:{}",PageRequest::Playlist("PLfilter".into()).cache_key());
        let reload=m.browse.gated(&page_key,||{let mut d=playlist("PLfilter",&["aaaaaaaaaaa"]);if let PageData::Playlist(p)=&mut d{p.cursor=Some("c1".into());}Ok(d)});
        let _first=m.browse.gated("more:c1",||Ok(more("bbbbbbbbbbb",None)));
        let second=m.browse.gated("more:c1",||Ok(more("ccccccccccc",None)));
        m.command(UiCommand::Retry);m.command(UiCommand::NearEnd(m.generation));tokio::task::yield_now().await;
        reload.send(()).unwrap();next(&mut m).await;
        m.command(UiCommand::NearEnd(m.generation));tokio::task::yield_now().await;
        match mode {
            "filter"=>apply_filter(&mut m,"ccc"),
            "clear"=>{apply_filter(&mut m,"ccc");m.command(UiCommand::FilterEdited(String::new(),m.seq));},
            "retry"=>m.command(UiCommand::Retry),
            "navigate"=>m.command(UiCommand::NavKey("home".into())),
            _=>for _ in 0..5{m.command(UiCommand::NearEnd(m.generation));},
        }
        tokio::task::yield_now().await;
        let calls=m.browse.calls().iter().filter(|s|s.as_str()=="more:c1").count();
        assert!(calls<=2,"mode={mode}; duplicate cursor restart");
        if matches!(mode,"repeat"|"filter") {
            assert_eq!(m.page.requested.as_deref(),Some("c1"));
            second.send(()).unwrap();next(&mut m).await;
            assert!(m.flat().iter().any(|r|matches!(r,FlatRow::Row{row,..}if row.id=="ccccccccccc")));
            assert!(!m.filter.failed);
        }
        println!("interleave mode={mode}: calls={calls} requested={:?} status={}",m.page.requested,view(&m).status);
    }
}
