//! Ports for the muse.ai video bridge: settings, the browser bridge that
//! renders videos, and the folder finished videos are written to.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::application::errors::ProxyError;

/// Bridge tokens and the job timeout, kept apart from the proxy config.
pub trait MuseBridgeSettings: Send + Sync {
    /// Token the Chrome extension presents; created on first call.
    fn bridge_token(&self) -> Result<String, ProxyError>;
    /// Token MCP clients present as `Authorization: Bearer`; created on first call.
    fn mcp_token(&self) -> Result<String, ProxyError>;
    /// Replace both tokens.
    fn rotate_tokens(&self) -> Result<(), ProxyError>;
    /// Seconds a render may take before it is cancelled (default 900).
    fn job_timeout_secs(&self) -> Result<u64, ProxyError>;
    /// Must be within `MIN_JOB_TIMEOUT_SECS..=MAX_JOB_TIMEOUT_SECS`.
    fn set_job_timeout_secs(&self, secs: u64) -> Result<(), ProxyError>;
}

pub const DEFAULT_JOB_TIMEOUT_SECS: u64 = 900;
pub const MIN_JOB_TIMEOUT_SECS: u64 = 60;
pub const MAX_JOB_TIMEOUT_SECS: u64 = 7200;

/// An image muse.ai should start the video from.
#[derive(Debug, Clone, PartialEq)]
pub struct InputImage {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// One render request handed to the bridge.
#[derive(Debug, Clone)]
pub struct VideoSpec {
    pub prompt: String,
    pub aspect_ratio: Option<String>,
    pub duration_seconds: Option<u32>,
    pub first_frame: Option<InputImage>,
    pub timeout: Duration,
}

/// The finished video, with whatever muse.ai wrote alongside it.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedVideo {
    pub mime: String,
    pub bytes: Vec<u8>,
    pub reply_text: String,
}

/// Why a render did not produce a video. `code` is one of the wire failure
/// codes (`signed_out`, `quota`, `no_video`, `page_changed`, `timeout`,
/// `cancelled`, `internal`) or a bridge code (`bridge_unavailable`,
/// `bridge_disconnected`, `bridge_replaced`).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderFailure {
    pub code: String,
    pub message: String,
    pub reply_text: Option<String>,
}

impl RenderFailure {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            reply_text: None,
        }
    }
}

/// State of the extension's muse.ai tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabState {
    Ready,
    Loading,
    Missing,
    SignedOut,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BridgeStatus {
    pub connected: bool,
    pub extension_version: Option<String>,
    pub tab: Option<TabState>,
    pub busy: bool,
    pub queue_len: usize,
    pub last_error: Option<String>,
}

/// Renders a video in the user's browser. One render runs at a time; others
/// wait their turn.
#[async_trait]
pub trait VideoBridge: Send + Sync {
    fn status(&self) -> BridgeStatus;
    async fn render(
        &self,
        spec: VideoSpec,
        progress: UnboundedSender<String>,
        cancel: CancellationToken,
    ) -> Result<RenderedVideo, RenderFailure>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedVideo {
    pub path: PathBuf,
    pub file_name: String,
}

/// Where finished videos are written and where first-frame images are read.
pub trait VideoFiles: Send + Sync {
    fn save(
        &self,
        job_id: &str,
        created_at_ms: i64,
        video: &RenderedVideo,
        prompt: &str,
    ) -> Result<SavedVideo, ProxyError>;
    fn videos_dir(&self) -> PathBuf;
    fn inputs_dir(&self) -> PathBuf;
}
