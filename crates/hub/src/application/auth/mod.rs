//! Auth and RBAC: who is calling, and what they may do.

pub mod permissions;
pub mod ports;
pub mod service;
pub mod use_cases;

pub use permissions::{CATALOGUE, INVOKE_PREFIX, PermissionSet, is_valid_permission};
pub use ports::{
    AuthRepository, Authenticator, PasswordHasher, Principal, RbacRepository, TokenService,
};
pub use service::AuthService;
pub use use_cases::{
    ApiKeyView, BootstrapAdmin, CreateApiKey, ListApiKeys, ManageRoles, ManageUsers, NewKey,
    NewUser, RevokeApiKey, UserUpdate, UserView,
};
