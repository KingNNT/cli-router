//! Use cases — orchestrators that own no framework deps.

pub mod admin;
pub mod handle_messages;
pub mod list_models;
pub mod provider_kinds;

pub use admin::{
    CompleteAnthropicOAuth, CompleteMuseLogin, CompleteOpenAiOAuth, GetAccountUsage, GetConfig,
    GetQuotaStatus, GetRecentRequests, GetStatus, GetUsageSummary, PatchConfig,
    StartAnthropicOAuth, StartMuseLogin, StartOpenAiOAuth, TestProvider, UpdateConfig,
};
pub use handle_messages::{
    CountTokensInput, CountTokensOutput, HandleMessages, HandleMessagesInput, HandleMessagesOutput,
};
pub use list_models::{ListModels, ModelEntry};
pub use provider_kinds::GetProviderKinds;
