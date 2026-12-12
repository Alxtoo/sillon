//! UI-owned queue, with a single bounded async forwarder into AppModel.
fn payload_cost(command: &UiCommand) -> usize {
    crate::mailbox::payload_cost(command).saturating_add(match command {
        UiCommand::SmartPrompt(c, _) => c.text.len().saturating_mul(128),
        UiCommand::DjPrompt(c) => c.text.len().saturating_mul(128),
        _ => 0,
    })
}
use std::{collections::VecDeque, sync::Mutex};
use ytm_app_runtime::vm::model::{UiCommand, studio_model::Command as StudioCommand};
pub const MAX_COMMANDS: usize = 128;
pub const MAX_BYTES: usize = 1024 * 1024;
pub struct Commands {
    /// Each admitted command carries a sequence number; the last one issued is kept beside them.
    pending: Mutex<(VecDeque<(UiCommand, u64)>, u64)>,
    wake: async_channel::Sender<()>,
}
/// Commands whose effect the model applies synchronously and whose views carry no sequence of
/// their own. The forwarder proves when the model has finished each one (see `forward`).
pub fn needs_barrier(command: &UiCommand) -> bool {
    matches!(
        command,
        UiCommand::AudioStudio(_) | UiCommand::ShortcutEdit(_)
    )
}
/// Whether applying `new` alone ends where applying `old` then `new` would: `new` sets the level
/// whenever `old` did, and `old` set no mute or the same one. A mute change is never dropped.
fn volume_replaces(old: &UiCommand, new: &UiCommand) -> bool {
    let fields = |c: &UiCommand| match c {
        UiCommand::Volume(v) => Some((Some(*v), None)),
        UiCommand::SetVolume { level, muted } => Some((*level, *muted)),
        _ => None,
    };
    matches!((fields(old), fields(new)), (Some((ol, om)), Some((nl, nm)))
        if (nl.is_some() || ol.is_none()) && (om.is_none() || om == nm))
}
/// A no-op the model accepts: a stale `NearEnd` generation is dropped without a toast
/// (`AppModel::command`). It only runs the per-command scope checks every command runs.
pub const PING: UiCommand = UiCommand::NearEnd(u64::MAX);
/// Forward one command. For barrier commands, a ping follows, and `processed(seq)` reaches the
/// mailbox once the model has taken the ping. The model handles a command synchronously on one
/// task, so by then every update it pushed for `command` is already queued ahead of the barrier.
/// Returns false when the model's input is closed.
pub async fn forward(
    tx: &tokio::sync::mpsc::Sender<UiCommand>,
    command: UiCommand,
    seq: u64,
    mailbox: &crate::mailbox::Mailbox,
) -> bool {
    let barrier = needs_barrier(&command);
    if tx.send(command).await.is_err() {
        return false;
    }
    if barrier {
        // Capacity 1: the slot frees only when the model receives the ping.
        if tx.send(PING).await.is_err() || tx.reserve().await.is_err() {
            return false;
        }
        mailbox.processed(seq);
    }
    true
}
impl Commands {
    pub fn new() -> (Self, async_channel::Receiver<()>) {
        let (wake, rx) = async_channel::bounded(1);
        (
            Self {
                pending: Mutex::default(),
                wake,
            },
            rx,
        )
    }
    /// Admits `command`, returning its sequence number.
    pub fn send(&self, command: UiCommand) -> Result<u64, &'static str> {
        let compact = command.clone();
        drop(command);
        let command = compact;
        let mut guard = self.pending.lock().unwrap();
        let (queue, last) = &mut *guard;
        let replace = queue.back().is_some_and(|(old, _)| {
            volume_replaces(old, &command)
                || matches!((old, &command),
                (UiCommand::SeekEntry { epoch: a, entry: i, .. }, UiCommand::SeekEntry { epoch: b, entry: j, .. })
                    if a == b && i == j)
                || matches!(
                (old, &command),
                (UiCommand::Seek(_), UiCommand::Seek(_))
                    | (UiCommand::SearchEdited(_), UiCommand::SearchEdited(_))
                    | (UiCommand::NearEnd(_), UiCommand::NearEnd(_))
            ) || matches!((old, &command),
                (UiCommand::AudioStudio(StudioCommand::Preamp(_)), UiCommand::AudioStudio(StudioCommand::Preamp(_))))
                || matches!((old, &command),
                (UiCommand::AudioStudio(StudioCommand::Band(a, _)), UiCommand::AudioStudio(StudioCommand::Band(b, _))) if a == b)
        });
        let bytes: usize = queue
            .iter()
            .take(queue.len() - usize::from(replace))
            .map(|(c, _)| payload_cost(c))
            .sum();
        if (!replace && queue.len() >= MAX_COMMANDS) || bytes + payload_cost(&command) > MAX_BYTES {
            return Err("Command backlog full; action was not accepted. Wait and retry.");
        }
        if replace {
            queue.pop_back();
        }
        // A coalesced command takes the newer number, so its barrier covers both.
        *last += 1;
        queue.push_back((command, *last));
        let _ = self.wake.try_send(());
        Ok(*last)
    }
    #[cfg(test)]
    pub fn pop(&self) -> Option<UiCommand> {
        self.pop_seq().map(|(c, _)| c)
    }
    pub fn pop_seq(&self) -> Option<(UiCommand, u64)> {
        self.pending.lock().unwrap().0.pop_front()
    }
    #[cfg(test)]
    /// The sequence number of the last admitted command.
    pub fn last_seq(&self) -> u64 {
        self.pending.lock().unwrap().1
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lyric_seeks_only_coalesce_for_the_same_account_and_entry() {
        let (commands, _) = Commands::new();
        let seek = |epoch, entry, seconds| UiCommand::SeekEntry {
            epoch,
            entry,
            seconds,
        };
        for command in [
            UiCommand::Seek(1.),
            UiCommand::Seek(2.),
            seek(1, 1, 3.),
            seek(1, 1, 4.),
            seek(1, 2, 5.),
            seek(2, 2, 6.),
            UiCommand::Seek(7.),
        ] {
            commands.send(command).unwrap();
        }
        for command in [
            UiCommand::Seek(2.),
            seek(1, 1, 4.),
            seek(1, 2, 5.),
            seek(2, 2, 6.),
            UiCommand::Seek(7.),
        ] {
            assert_eq!(commands.pop(), Some(command));
        }
        assert!(commands.pop().is_none());
    }

    #[test]
    fn drag_coalesces_but_discrete_commands_are_barriers_and_overflow_is_reported() {
        let (commands, _) = Commands::new();
        for v in 0..1000 {
            commands.send(UiCommand::Volume(v as f64)).unwrap();
        }
        commands.send(UiCommand::Next).unwrap();
        commands.send(UiCommand::Volume(5.)).unwrap();
        assert_eq!(commands.pop(), Some(UiCommand::Volume(999.)));
        assert_eq!(commands.pop(), Some(UiCommand::Next));
        assert_eq!(commands.pop(), Some(UiCommand::Volume(5.)));
        // A mute change is never coalesced away and keeps its place between volume levels;
        // only merges that end in the same state happen.
        let set = |level, muted| UiCommand::SetVolume { level, muted };
        for command in [
            UiCommand::Volume(1.),
            set(None, Some(true)),
            set(None, Some(false)),
            UiCommand::Volume(2.),
            UiCommand::Volume(3.),
            // A slider step absorbs a pure level before it, and repeats of itself.
            set(Some(4.), Some(false)),
            set(Some(5.), Some(false)),
            // A pure level never absorbs the slider's unmute, nor a mute its level.
            UiCommand::Volume(6.),
            set(None, Some(true)),
            set(Some(7.), None),
        ] {
            commands.send(command).unwrap();
        }
        for expected in [
            UiCommand::Volume(1.),
            set(None, Some(true)),
            set(None, Some(false)),
            set(Some(5.), Some(false)),
            UiCommand::Volume(6.),
            set(None, Some(true)),
            set(Some(7.), None),
        ] {
            assert_eq!(commands.pop(), Some(expected));
        }
        assert!(commands.pop().is_none());
        for _ in 0..MAX_COMMANDS {
            commands.send(UiCommand::Next).unwrap();
        }
        assert!(commands.send(UiCommand::Previous).is_err());
        for _ in 0..MAX_COMMANDS {
            assert_eq!(commands.pop(), Some(UiCommand::Next));
        }
    }
}

#[test]
fn studio_coalesces_only_adjacent_same_control_assignments() {
    let (commands, _) = Commands::new();
    let expected = [
        StudioCommand::Preamp(1.),
        StudioCommand::Band(0, 2.),
        StudioCommand::Band(1, 3.),
        StudioCommand::Preamp(4.),
    ];
    for command in &expected {
        for _ in 0..160 {
            commands
                .send(UiCommand::AudioStudio(command.clone()))
                .unwrap();
        }
    }
    commands.send(UiCommand::Next).unwrap();
    commands
        .send(UiCommand::AudioStudio(StudioCommand::Preamp(5.)))
        .unwrap();
    for command in expected {
        assert_eq!(commands.pop(), Some(UiCommand::AudioStudio(command)));
    }
    assert_eq!(commands.pop(), Some(UiCommand::Next));
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(StudioCommand::Preamp(5.)))
    );
    assert!(commands.pop().is_none());
}

/// The barrier follows every update the model pushed while handling the command, even when the
/// model takes its time or pushes nothing (an error or a no-op), and only barrier commands get one.
#[test]
fn barrier_follows_the_models_reply_for_studio_and_shortcut_edits_only() {
    use crate::mailbox::{Delivery, Mailbox};
    use ytm_app_runtime::vm::ports::UiSink;
    use ytm_app_runtime::{shortcuts::Edit, vm::model::UiUpdate};
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (mailbox, _) = Mailbox::new();
    let mailbox = std::sync::Arc::new(mailbox);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<UiCommand>(1);
    let model_box = mailbox.clone();
    // A stand-in model: one task, each command handled synchronously before the next recv.
    let model = rt.spawn(async move {
        let mut pings = 0;
        while let Some(command) = rx.recv().await {
            if command == PING {
                pings += 1;
                continue;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            if !matches!(command, UiCommand::ShortcutEdit(_)) {
                model_box.send(UiUpdate::Toast(Some(format!("{command:?}"))));
            }
        }
        pings
    });
    let sent = [
        UiCommand::Next,
        UiCommand::AudioStudio(StudioCommand::Reset),
        UiCommand::ShortcutEdit(Edit::ResetAll),
    ];
    rt.block_on(async {
        for (seq, command) in sent.iter().cloned().enumerate() {
            assert!(forward(&tx, command, seq as u64 + 1, &mailbox).await);
        }
    });
    drop(tx);
    assert_eq!(rt.block_on(model).unwrap(), 2);
    let toast = |c: &UiCommand| Delivery::Update(Box::new(UiUpdate::Toast(Some(format!("{c:?}")))));
    assert_eq!(
        mailbox.drain(),
        [
            toast(&sent[0]),
            toast(&sent[1]),
            Delivery::Processed(2),
            Delivery::Processed(3),
        ]
        .into_iter()
        .collect::<VecDeque<_>>()
    );
}
