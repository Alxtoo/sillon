use super::*;

#[derive(Default)]
pub(super) struct SessionActions {
    revision: u64,
    pub(super) undo: Option<(u64, QueueSnapshot)>,
    // A restore is only resumable once the native player confirms it loaded paused.
    pub(super) restoring: Option<f64>,
    pub(super) resume: Option<(u64, f64)>,
}

impl<E: Engine, S: Streams, R: Radio, H: History, Q: QueueStore> Actor<E, S, R, H, Q> {
    pub(super) fn manual_edit(&mut self, edit: impl FnOnce(&mut Queue)) {
        let before = self.queue.snapshot(0.);
        edit(&mut self.queue);
        self.after_edit();
        if before.items == self.queue.items() {
            return;
        }
        self.session.revision += 1;
        self.session.undo = Some((self.session.revision, before));
        self.report_options();
    }

    pub(super) fn undo_queue_edit(&mut self, token: u64) {
        let Some((_, before)) = self.session.undo.take_if(|(id, _)| *id == token) else {
            return;
        };
        self.queue.undo_edit(before);
        self.after_edit();
        self.report_options();
    }

    pub(super) fn discard_undo(&mut self) {
        if self.session.undo.take().is_some() {
            self.report_options();
        }
    }

    pub(super) fn discard_resume(&mut self) {
        self.session.restoring = None;
        if self.session.resume.take().is_some() {
            self.report_options();
        }
    }
}
