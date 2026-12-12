//! Audio playback through libmpv, loaded at runtime.

pub mod discovery;
mod events;
pub use discovery::{DiscoveryPlay, DiscoverySignals};
mod ffi;
mod mpv;
mod options;
mod player;
pub mod queue;
pub mod studio;
mod studio_live;

pub use events::{EndReason, PlaybackState, PlayerEvent};
pub use mpv::MpvError;
pub use options::{normalization_gain_db, per_file_options};
pub use player::{AudioDevice, Player, PlayerConfig, parse_audio_devices};
pub use queue::{Advance, Queue, QueueItem, QueueSnapshot, Removed, Repeat, ShuffleMode};
pub use studio::{StudioSettings, audio_filter_chain};

pub mod controller;
pub mod play_log;

pub use controller::{
    Command, ControllerHandle, Deps, Engine, History, Notice, PlaybackEvent, PlaybackStatus,
    QueueStore, QueueView, Radio, SleepTimer, Streams, spawn as spawn_controller,
};

pub mod adapters;
pub use adapters::DbQueueStore;
