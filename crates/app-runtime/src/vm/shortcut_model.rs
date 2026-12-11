use super::*;
use crate::shortcuts::{Action, Edit};

impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    pub(super) fn shortcut_edit(&mut self, edit: Edit) {
        let s = &mut self.settings.shortcuts;
        let result = match edit {
            Edit::Assign(a, b, replace) => s.assign(a, &b, replace),
            Edit::Clear(a) => s.assign(a, "", false),
            Edit::Reset(a) => s.assign(a, a.default_binding(), false),
            Edit::ResetAll => {
                *s = Default::default();
                Ok(())
            }
            Edit::GlobalEnabled(on) => {
                s.global_enabled = on;
                Ok(())
            }
            Edit::Global(a, on) if a.global() => {
                if on {
                    s.global_actions.insert(a.id().into());
                } else {
                    s.global_actions.remove(a.id());
                }
                Ok(())
            }
            Edit::Global(_, _) => Err("This action is not available globally".into()),
        };
        if let Err(error) = result {
            self.toast(&error);
            return;
        }
        self.ui
            .send(UiUpdate::Shortcuts(s.clone(), self.busy_account));
        self.save_settings_later();
    }

    pub(super) fn shortcut(&mut self, action: Action) {
        let command = match action {
            Action::PlayPause => UiCommand::TogglePause,
            Action::Next => UiCommand::Next,
            Action::Previous => UiCommand::Previous,
            Action::SeekForward | Action::SeekBack => {
                let now = self.playing.now();
                if !now.has_track {
                    return;
                }
                UiCommand::Seek(
                    (now.position
                        + if action == Action::SeekForward {
                            10.
                        } else {
                            -10.
                        })
                    .clamp(0., now.duration.max(0.)),
                )
            }
            Action::VolumeUp => UiCommand::Volume(self.settings.volume + 5.),
            Action::VolumeDown => UiCommand::Volume(self.settings.volume - 5.),
            // The player's real mute, never a saved volume of 0. The model's state already
            // includes mutes applied but not yet reported; a stale report costs one toggle.
            Action::Mute => UiCommand::SetVolume {
                level: None,
                muted: Some(!self.muted),
            },
            Action::Like => UiCommand::LikeCurrent,
            Action::Shuffle => UiCommand::ToggleShuffle,
            Action::Repeat => UiCommand::CycleRepeat,
            Action::Home | Action::Library | Action::Stats | Action::Dj | Action::Settings => {
                UiCommand::NavKey(action.id().into())
            }
            Action::Back => UiCommand::Back,
            Action::Forward => UiCommand::Forward,
            Action::Mini => UiCommand::ToggleMiniPlayer,
            Action::Queue => {
                self.queue_open = true;
                self.ui.send(UiUpdate::QueueOpen(true));
                return;
            }
            Action::Search | Action::Filter | Action::NowPlaying => {
                self.ui.send(UiUpdate::ShortcutUi(action));
                return;
            }
        };
        self.command(command);
    }
}
