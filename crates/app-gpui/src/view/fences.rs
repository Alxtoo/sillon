//! Per-surface fences for unqualified confirmations (P11.5d fix round 2).
//!
//! Studio and shortcut edits: the model applies them synchronously, so the forwarder can prove
//! when each one is done (`commands::forward`). A surface is *synced* when every command it sent
//! has been proved; only then does its mirror reflect the runtime, and only then may a callback
//! send a command whose target is the runtime's current state.
//!
//! Extension consent needs no fence: the host issues an identity for each consent and grants a
//! `Confirm` only for the consent pending under the identity it carries (P115D-R3-001).
use super::*;

/// Commands `View::fence_sent` records.
pub(super) fn tracks(command: &UiCommand) -> bool {
    matches!(
        command,
        UiCommand::AudioStudio(_) | UiCommand::ShortcutEdit(_)
    )
}

impl View {
    pub fn processed(&mut self, seq: u64) {
        self.processed = self.processed.max(seq);
    }
    pub(super) fn studio_synced(&self) -> bool {
        self.processed >= self.studio_sent
    }
    pub(super) fn shortcuts_synced(&self) -> bool {
        self.processed >= self.shortcut_sent
    }
    /// After admission: the sent command retires its surface's callbacks until it is proved.
    pub(super) fn fence_sent(&mut self, command: &UiCommand, seq: u64) {
        match command {
            UiCommand::AudioStudio(_) => self.studio_sent = seq,
            UiCommand::ShortcutEdit(_) => {
                self.shortcut_sent = seq;
                // An armed Reset all was confirmed for the settings before this edit.
                self.shortcut_reset_confirm = false;
            }
            _ => {}
        }
    }
}
