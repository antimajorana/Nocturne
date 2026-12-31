#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
//! Nocturne engine (layer L4): the session and the command registry.
//!
//! **Everything is a command.** Every user-visible action is a `CommandSpec` with an
//! id, a label, a documented parameter list and a `run` function. The window, the
//! command line and (later) a control channel or MCP server all dispatch by id, so
//! one test covers all of them. Programmatic calls never open dialogs.
//!
//! `Session::run` also catches a panic that escapes a command and turns it into an
//! error, so a bug cannot take the app down. That is a safety net, not a licence:
//! the command code itself avoids `unwrap`, `expect` and `panic`.

pub mod annotated_pdf;
pub mod canvas;
mod commands;
pub mod conflicts;
mod error;
pub mod folio;
mod json;
pub mod ocr;
pub mod reading;
pub mod recovery;
pub mod sample;
mod session;
pub mod sync;
mod tool_state;

pub use commands::{CommandSpec, Output, Params, registry};
pub use error::EngineError;
pub use json::{commands_json, output_json, params_from_json};
pub use ocr::{NativeOcrBackend, OcrMode, VisionObservation, base64};
pub use session::Session;
pub use sync::{
    DEFAULT_KDRIVE_ENDPOINT, DEFAULT_KDRIVE_REMOTE_PATH, KDRIVE_TOKEN_KEY, SecretStore, StagedSync, SyncConfig, SyncError, SyncHttpClient,
    SyncHttpMethod, SyncHttpRequest, SyncHttpResponse, SyncReport, apply_staged_sync, stage_sync,
};
pub use tool_state::{
    DockRoster, DockTool, ERASER_SIZES, EraserKind, EraserToggleMode, InkActiveMode, InkOptions, InkPenKind, InkToolState, LibraryView,
    MAX_ERASER_WIDTH, MIN_ERASER_WIDTH, StudioOptions, ToolbarDock, UiLayoutMode,
};
