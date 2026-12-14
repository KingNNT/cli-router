//! Frameworks ring: axum-specific glue + drivers.

pub mod admin;
pub mod error;
pub mod handler;
pub mod host_guard;
pub mod listen;
pub mod mcp;
pub mod muse_bridge;
pub mod openapi;
pub mod server;
pub mod stream;

pub use admin::{AdminState, build_admin_router};
pub use error::ProxyError;
pub use muse_bridge::{MuseState, build_muse_router};
pub use server::build_router;
