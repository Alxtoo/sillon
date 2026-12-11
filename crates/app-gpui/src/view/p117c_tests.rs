//! P11.7c: banner action, duplicate prompt wording and the appearance preview.
use super::{UiCommand, UiUpdate, regressions::setup, settings::tests::click};
use gpui_kit::base::test_support::find;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use ytm_app_runtime::vm::messages::{BannerAction, BannerView};
use ytm_app_runtime::vm::model::{DialogView, PageKind};

fn label(cx: &mut VisualTestContext, id: &'static str) -> Option<String> {
    cx.update(|w, _| find(w, &[], &id.into()).and_then(|n| n.label().map(str::to_owned)))
}
fn signed_in(view: &Entity<super::View>, cx: &mut VisualTestContext, signed_in: bool) {
    let mut settings = super::settings::tests::settings();
    settings.signed_in = signed_in;
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Settings(settings), cx)));
}
fn banner(view: &Entity<super::View>, cx: &mut VisualTestContext, action: Option<BannerAction>) {
    let text = "Synthetic banner".into();
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Banner(Some(BannerView { text, action })), cx)
        })
    });
}

/// GAP-001: Slint `Banner` shows the runtime action and sends `BannerAction`.
#[gpui_kit::test]
fn banner_action_follows_the_runtime_banner(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    signed_in(&view, cx, true);
    for (action, name) in [
        (BannerAction::SignIn, "Sign in"),
        (BannerAction::Retry, "Retry"),
    ] {
        banner(&view, cx, Some(action));
        assert_eq!(label(cx, "banner-action").as_deref(), Some(name));
        click(cx, "banner-action");
        assert_eq!(commands.pop(), Some(UiCommand::BannerAction));
    }
    banner(&view, cx, None);
    assert_eq!(label(cx, "banner-action"), None);
    // Signed out, the account Sign in beside the banner is the single Sign in.
    signed_in(&view, cx, false);
    banner(&view, cx, Some(BannerAction::SignIn));
    assert_eq!(label(cx, "banner-action"), None);
    assert_eq!(label(cx, "signin").as_deref(), Some("Sign in"));
    assert_eq!(commands.pop(), None);
}

#[gpui_kit::test]
fn duplicate_prompt_uses_slint_wording(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                UiUpdate::Dialog(DialogView::Duplicate("Already in the playlist".into())),
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert_eq!(label_at(cx, 0).as_deref(), Some("Skip"));
    assert_eq!(label_at(cx, 1).as_deref(), Some("Add anyway"));
    click(cx, ("popup-choice", 1usize));
    assert_eq!(commands.pop(), Some(UiCommand::Duplicate(true)));
}
fn label_at(cx: &mut VisualTestContext, i: usize) -> Option<String> {
    cx.update(|w, _| {
        find(w, &[], &("popup-choice", i).into()).and_then(|n| n.label().map(str::to_owned))
    })
}

/// GAP-004: the preview is drawn from the live tokens, so a setting change repaints it.
#[gpui_kit::test]
fn appearance_preview_follows_live_tokens(cx: &mut TestAppContext) {
    let (view, cx, _commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(super::settings::tests::settings()), cx);
            s.apply(
                UiUpdate::Page(super::settings::tests::page(1, PageKind::Settings)),
                cx,
            );
            s.settings_category = 1;
        })
    });
    assert!(
        label(cx, "appearance-preview")
            .is_some_and(|l| l.starts_with("Appearance preview: Home, Preview song"))
    );
    let height = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            find(w, &[], &"appearance-preview".into())
                .unwrap()
                .bounds()
                .size
                .height
        })
    };
    let before = height(cx);
    let larger = ytm_app_runtime::settings::AppearanceSettings {
        text_scale: 125,
        ..Default::default()
    };
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Appearance((&larger).into()), cx)
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(height(cx) > before, "{before:?}");
}
