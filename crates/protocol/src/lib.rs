//! The WebSocket protocol between the web UI and the Zerux server: Effect RPC messages as JSON,
//! large frames in parts, and (feature `validate`) the method schemas exported from the UI's
//! contracts.

pub mod frames;
pub mod message;
#[cfg(feature = "validate")]
pub mod schema;

pub use message::{Cause, Exit, FromClient, FromServer, Request, RequestId};
