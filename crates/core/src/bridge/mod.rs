mod browse_calls;
mod client;
mod identity;
mod protocol;
mod supervisor;

use std::time::Duration;

pub use client::{BridgeClient, BridgeError, BridgeEvent};
pub use identity::{AccountIdentity, IdentityFailure, IdentitySource};
pub use protocol::{ErrorKind, PROTOCOL_VERSION};
pub use supervisor::{Backoff, BridgeConfig, BridgeHandle, BridgeStatus, Hello};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
pub const STREAM_TIMEOUT: Duration = Duration::from_secs(15);
/// `session.set` / `session.refresh` download the player script and may run BotGuard.
pub const SESSION_TIMEOUT: Duration = Duration::from_secs(30);
