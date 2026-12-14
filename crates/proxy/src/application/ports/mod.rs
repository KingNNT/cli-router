//! Port traits — what the use case needs from the outer rings.

pub mod account_usage;
pub mod config;
pub mod muse_bridge;
pub mod provider;
pub mod quota;
pub mod request_log;
pub mod request_log_read;
pub mod upstream;
pub mod usage_parser;

pub use account_usage::{AccountUsagePort, AccountUsageRegistry};
pub use config::ConfigRepository;
pub use muse_bridge::{
    BridgeStatus, InputImage, MuseBridgeSettings, RenderFailure, RenderedVideo, SavedVideo,
    TabState, VideoBridge, VideoFiles, VideoSpec,
};
pub use provider::{ApiFormat, Direction, FormatSupport, Provider};
pub use quota::QuotaPort;
pub use request_log::RequestLogPort;
pub use request_log_read::{
    ModelBreakdownRow, QuotaSeedRow, RequestLogReadPort, TranslationCounts,
};
pub use upstream::{BoxedByteStream, BoxedError, UpstreamResponse};
pub use usage_parser::UsageParser;
