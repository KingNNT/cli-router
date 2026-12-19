//! Frameworks ring: axum-specific glue + drivers.

pub mod access;
pub mod admin;
pub mod auth;
pub mod collected;
pub mod error;
pub mod handler;
pub mod listen;
pub mod openapi;
pub mod server;
pub mod stream;

pub use admin::{AdminState, build_admin_router};
pub use error::ProxyError;
pub use server::build_router;
