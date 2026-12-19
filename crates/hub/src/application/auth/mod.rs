//! Auth and RBAC: who is calling, and what they may do.

pub mod permissions;

pub use permissions::{CATALOGUE, INVOKE_PREFIX, PermissionSet, is_valid_permission};
