//! Use cases — orchestrators that own no framework deps.

pub mod admin;
pub mod credential_kinds;
pub mod handle_messages;
pub mod list_models;
pub mod muse_video;

pub use admin::{
    CompleteAnthropicOAuth, CompleteMuseLogin, CompleteOpenAiOAuth, GetAccountUsage, GetConfig,
    GetQuotaStatus, GetRecentRequests, GetStatus, GetUsageSummary, PatchConfig,
    StartAnthropicOAuth, StartMuseLogin, StartOpenAiOAuth, TestCredential, UpdateConfig,
};
pub use credential_kinds::GetCredentialKinds;
pub use handle_messages::{
    CountTokensInput, CountTokensOutput, HandleMessages, HandleMessagesInput, HandleMessagesOutput,
};
pub use list_models::{ListModels, ModelEntry};
pub use muse_video::{JobState, JobView, MuseVideoJobs, StartVideo};
