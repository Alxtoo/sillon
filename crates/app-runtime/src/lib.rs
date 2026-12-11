//! Renderer-neutral application model, services and shared business logic.
//! Frontends inject URL dispatch and sign-in executable selection, and implement UiSink.

pub mod ai;
pub mod appearance;
pub mod artwork_accent;
pub mod browse_cli;
pub mod capture_cli;
pub mod cli;
pub mod discovery;
pub mod export_directory;
pub mod extensions;
pub mod folder_artwork;
pub mod images;
pub mod library_index;
pub mod listening_history;
pub mod listening_stats;
pub mod login_process;
pub mod mini_player;
pub mod perf;
pub mod playlist_organisation;
pub mod playlist_snapshots;
pub mod profile;
pub mod services;
pub mod settings;
pub mod shortcuts;
pub mod shuffle_sim;
pub mod single_instance;
mod smart_ai;
pub mod smart_playlists;
mod studio_settings;
pub mod updates;
pub mod vm;

pub mod smart_dj;

pub mod dj_prompts;
