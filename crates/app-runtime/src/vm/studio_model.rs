use super::*;
use ytm_player::studio::{CUSTOM, FALLBACK_STATUS, StudioSettings, gain};

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Enable(bool),
    Preamp(f64),
    Band(usize, f64),
    PreventClipping(bool),
    Select(String),
    SaveAs(String),
    Rename(String),
    Delete,
    ConfirmDelete,
    CancelDelete,
    Reset,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub settings: StudioSettings,
    pub names: Vec<String>,
    pub selected: usize,
    pub user_selected: bool,
    pub confirm_delete: bool,
    pub status: String,
}

#[derive(Default)]
pub(super) struct State {
    delete: Option<String>,
    error: &'static str,
}

impl State {
    fn view(&self, settings: &StudioSettings, failed: bool) -> View {
        let mut names: Vec<_> = settings.presets().into_iter().map(|p| p.name).collect();
        if settings.selected_preset == CUSTOM {
            names.push(CUSTOM.into());
        }
        let selected = names
            .iter()
            .position(|name| name == &settings.selected_preset)
            .unwrap_or(0);
        View {
            settings: settings.clone(),
            names,
            selected,
            user_selected: settings
                .user_presets
                .iter()
                .any(|p| p.name == settings.selected_preset),
            confirm_delete: self.delete.as_ref() == Some(&settings.selected_preset),
            status: if failed { FALLBACK_STATUS } else { self.error }.into(),
        }
    }
}

impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    pub(super) fn push_studio(&self) {
        self.ui.send(UiUpdate::AudioStudio(self.studio.view(
            &self.settings.audio_studio,
            self.player.audio_studio_failed(),
        )));
    }
    pub(super) fn studio_command(&mut self, command: Command) {
        let s = &mut self.settings.audio_studio;
        let before = s.clone();
        self.studio.error = "";
        if !matches!(command, Command::ConfirmDelete) {
            self.studio.delete = None;
        }
        let result = match command {
            Command::Enable(value) => {
                s.enabled = value;
                Ok(())
            }
            Command::PreventClipping(value) => {
                s.prevent_clipping = value;
                Ok(())
            }
            Command::Preamp(value) => {
                s.preamp = gain(value, 6.);
                s.selected_preset = CUSTOM.into();
                Ok(())
            }
            Command::Band(index, value) => {
                if let Some(band) = s.bands.get_mut(index) {
                    *band = gain(value, 12.);
                    s.selected_preset = CUSTOM.into();
                }
                Ok(())
            }
            Command::Select(name) => {
                s.select(&name);
                Ok(())
            }
            Command::SaveAs(name) => s.save_as(&name),
            Command::Rename(name) => s.rename(&name),
            Command::Reset => {
                s.select("Flat");
                Ok(())
            }
            Command::Delete => {
                if s.user_presets.iter().any(|p| p.name == s.selected_preset) {
                    self.studio.delete = Some(s.selected_preset.clone());
                }
                Ok(())
            }
            Command::ConfirmDelete => {
                if self.studio.delete.take().as_ref() == Some(&s.selected_preset) {
                    s.delete_selected();
                }
                Ok(())
            }
            Command::CancelDelete => Ok(()),
        };
        if let Err(error) = result {
            self.studio.error = error;
        }
        if before != *s {
            // Preset metadata does not rebuild an otherwise identical chain.
            if before.enabled != s.enabled
                || before.preamp != s.preamp
                || before.bands != s.bands
                || before.prevent_clipping != s.prevent_clipping
            {
                self.player.set_audio_studio(s.clone());
            }
            self.save_settings_later();
        }
        self.push_studio();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fallback_is_inline_and_keeps_settings() {
        let s = StudioSettings {
            enabled: true,
            preamp: 3.,
            ..Default::default()
        };
        let view = State::default().view(&s, true);
        assert_eq!(view.status, FALLBACK_STATUS);
        assert_eq!(view.settings, s);
    }
}
