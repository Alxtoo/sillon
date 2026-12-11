//! Local patch (Sillon): runs the `elements::wheel_ease` unit tests. The vendored
//! lib-test target cannot build here (it needs test font assets and `util_macros` that the
//! published crate omits), so this target compiles that one module against the public API.
pub use gpui::{App, Pixels, Point, ScrollDelta, Size, Window, point, px};

#[path = "../src/elements/wheel_ease.rs"]
#[allow(dead_code)]
mod wheel_ease;
