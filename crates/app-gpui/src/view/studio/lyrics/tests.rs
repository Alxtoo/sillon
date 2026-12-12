use super::{UiCommand, UiUpdate, View};
use crate::view::{regressions::setup, settings::tests::click};
use gpui_kit::base::test_support::{find, texts};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, px, size};
use std::path::Path;

fn open(view: &Entity<View>, cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(900.), px(600.)));
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.appearance.text_scale = 120;
            s.now.has_track = true;
            s.now.entry = Some(1);
            s.now.video_id = "synthetic-a".into();
            s.now.title = "Sample".into();
            s.now.duration = 12.;
            s.now.playing = true;
            s.open_now(w, cx);
        })
    });
}

fn pick(cx: &mut VisualTestContext, file: Option<&Path>) {
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && !options.directories);
        file.map(|p| vec![p.to_owned()])
    });
    cx.run_until_parked();
}

fn shown(cx: &mut VisualTestContext, id: &'static str) -> Option<String> {
    cx.update(|w, _| {
        find(w, &[], &id.into()).and_then(|node| {
            assert!(node.visible(), "{id} not visible");
            node.label().map(str::to_owned)
        })
    })
}

fn position(view: &Entity<View>, cx: &mut VisualTestContext, position: f64) {
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                UiUpdate::Position {
                    position,
                    elapsed: String::new(),
                },
                cx,
            );
        })
    });
}

#[gpui_kit::test]
fn follows_the_player_clock_and_seeks_only_on_activation(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.lrc");
    std::fs::write(
        &file,
        "[00:02]first\n[00:04.25]middle\n[00:08]last\n[00:13]beyond",
    )
    .unwrap();
    open(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.account_epoch = 7;
            s.now.entry = Some(11);
            cx.notify();
        })
    });
    let seek = |seconds| UiCommand::SeekEntry {
        epoch: 7,
        entry: 11,
        seconds,
    };
    click(cx, "lyrics-load");
    pick(cx, Some(&file));
    assert!(shown(cx, "lyrics-current").is_none());
    assert!(shown(cx, "lyrics-next").unwrap().contains("first"));
    position(&view, cx, 4.25);
    for (id, word) in [
        ("lyrics-prev", "first"),
        ("lyrics-current", "middle"),
        ("lyrics-next", "last"),
    ] {
        assert!(shown(cx, id).unwrap().contains(word));
        cx.update(|w, _| assert!(texts(w).iter().any(|t| t.visible() && t.text() == word)));
    }
    assert!(shown(cx, "lyrics-current").unwrap().contains("0:04.25"));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            let mut pause = s.now.clone();
            pause.playing = false;
            s.apply(UiUpdate::Now(pause), cx);
        })
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(8));
    assert!(commands.pop().is_none());
    cx.update(|w, cx| view.read(cx).volume.read(cx).focus.clone().focus(w, cx));
    cx.simulate_keystrokes("tab");
    cx.update(|w, _| {
        assert_eq!(
            find(w, &[], &"lyrics-prev".into()).unwrap().focused(),
            Some(true)
        )
    });
    let keystroke = cx.update(|_, cx| {
        gpui_kit::Keystroke::parse_with_os("enter", cx.platform_info().os).unwrap()
    });
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    assert_eq!(commands.pop(), Some(seek(2.)));
    click(cx, "lyrics-next");
    assert_eq!(commands.pop(), Some(seek(8.)));
    assert!(shown(cx, "lyrics-current").unwrap().contains("middle"));
    position(&view, cx, 8.);
    assert!(shown(cx, "lyrics-current").unwrap().contains("last"));
    click(cx, "lyrics-next");
    assert!(commands.pop().is_none());
    position(&view, cx, 2.);
    assert!(shown(cx, "lyrics-current").unwrap().contains("first"));
    click(cx, "lyrics-next");
    assert_eq!(commands.pop(), Some(seek(4.25)));
    click(cx, "studio");
    assert!(shown(cx, "lyrics-current").unwrap().contains("first"));
    click(cx, "lyrics-clear");
    assert!(shown(cx, "lyrics-current").is_none());
    assert!(commands.pop().is_none());
}

#[gpui_kit::test]
fn lyric_without_a_queue_entry_cannot_fall_back_to_manual_seek(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.lrc");
    std::fs::write(&file, "[00:02]first").unwrap();
    open(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.now.entry = None;
            cx.notify();
        })
    });
    click(cx, "lyrics-load");
    pick(cx, Some(&file));
    assert!(!shown(cx, "lyrics-next").unwrap().contains("Seek to"));
    click(cx, "lyrics-next");
    assert!(commands.pop().is_none());
}

#[gpui_kit::test]
fn cancelled_and_invalid_replacements_preserve_valid_words(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.lrc");
    std::fs::write(&file, "[00:00]sample").unwrap();
    open(&view, cx);
    click(cx, "lyrics-load");
    pick(cx, Some(&file));
    click(cx, "lyrics-load");
    pick(cx, None);
    assert!(shown(cx, "lyrics-current").unwrap().contains("sample"));
    std::fs::write(&file, "untimed").unwrap();
    click(cx, "lyrics-load");
    pick(cx, Some(&file));
    assert!(
        shown(cx, "lyrics-error")
            .unwrap()
            .contains("No timed lyrics")
    );
    assert!(shown(cx, "lyrics-current").unwrap().contains("sample"));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.now.duration = 0.;
            cx.notify();
        })
    });
    click(cx, "lyrics-current");
    assert!(commands.pop().is_none());
    click(cx, "collapse");
    open(&view, cx);
    assert!(shown(cx, "lyrics-current").unwrap().contains("sample"));
    click(cx, "lyrics-clear");
    assert!(shown(cx, "lyrics-current").is_none());
    assert!(shown(cx, "lyrics-error").is_none());
    assert!(commands.pop().is_none());
}

#[gpui_kit::test]
fn late_pickers_cannot_cross_tracks_accounts_or_transport_loss(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.lrc");
    std::fs::write(&file, "[00:00]private").unwrap();
    open(&view, cx);
    for change in ["track", "repeated-track", "account", "failure"] {
        click(cx, "lyrics-load");
        pick(cx, Some(&file));
        assert!(shown(cx, "lyrics-current").is_some());
        click(cx, "lyrics-load");
        cx.update(|_, cx| {
            view.update(cx, |s, cx| match change {
                "track" | "repeated-track" => {
                    let mut other = s.now.clone();
                    if change == "track" {
                        other.video_id = "synthetic-b".into();
                    } else {
                        other.entry = Some(2);
                    }
                    s.apply(UiUpdate::Now(other), cx);
                }
                "account" => {
                    s.account_changed(s.account_epoch + 1, cx);
                    s.playback_ready(s.account_epoch);
                }
                _ => s.transport_error("synthetic".into(), cx),
            })
        });
        assert!(shown(cx, "lyrics-current").is_none());
        if change != "failure" {
            open(&view, cx);
        }
        pick(cx, Some(&file));
        assert!(shown(cx, "lyrics-current").is_none());
    }
    assert!(commands.pop().is_none());
}
