//! Primary-instance-only window state and bounded, payload-free diagnostics.
pub mod edits;
mod geometry;
mod log_files;
mod logger;
pub mod operations;
mod paths;
pub mod projects;
pub mod recovery;
pub mod servers;
mod state;

pub use geometry::{WindowBounds, WorkArea, clamp_window};
pub use logger::{BoundedLogger, EventKind, LogError, LogEvent, MAX_DETAIL_CHARS, redact_detail};
pub use paths::{make_data_root, resolve_data_root};
pub use state::{StateError, WindowStateStore};
