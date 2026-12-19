//! JSON text frames between the proxy and the Chrome extension.

use serde::{Deserialize, Serialize};

use crate::application::ports::TabState;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromExtension {
    Hello {
        version: String,
        tab: TabState,
    },
    Status {
        tab: TabState,
        #[serde(default)]
        generating: bool,
    },
    Progress {
        job: String,
        note: String,
    },
    VideoBegin {
        job: String,
        mime: String,
        size: u64,
    },
    VideoChunk {
        job: String,
        seq: u64,
        data_b64: String,
    },
    VideoEnd {
        job: String,
        #[serde(default)]
        reply_text: String,
    },
    Failed {
        job: String,
        code: String,
        message: String,
        #[serde(default)]
        reply_text: Option<String>,
    },
    Pong,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FrameB64 {
    pub mime: String,
    pub data_b64: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToExtension {
    Job {
        job: String,
        prompt: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        aspect_ratio: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration_seconds: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        first_frame: Option<FrameB64>,
        timeout_ms: u64,
    },
    Cancel {
        job: String,
    },
    Ping,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(v: serde_json::Value) -> FromExtension {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn parses_each_extension_message() {
        assert_eq!(
            parse(json!({"type":"hello","version":"0.1.0","tab":"ready"})),
            FromExtension::Hello {
                version: "0.1.0".into(),
                tab: TabState::Ready
            }
        );
        assert_eq!(
            parse(json!({"type":"status","tab":"signed_out"})),
            FromExtension::Status {
                tab: TabState::SignedOut,
                generating: false
            }
        );
        assert_eq!(
            parse(json!({"type":"progress","job":"j","note":"rendering"})),
            FromExtension::Progress {
                job: "j".into(),
                note: "rendering".into()
            }
        );
        assert_eq!(
            parse(json!({"type":"video_begin","job":"j","mime":"video/mp4","size":3})),
            FromExtension::VideoBegin {
                job: "j".into(),
                mime: "video/mp4".into(),
                size: 3
            }
        );
        assert_eq!(
            parse(json!({"type":"video_chunk","job":"j","seq":0,"data_b64":"AQID"})),
            FromExtension::VideoChunk {
                job: "j".into(),
                seq: 0,
                data_b64: "AQID".into()
            }
        );
        assert_eq!(
            parse(json!({"type":"video_end","job":"j","reply_text":"done"})),
            FromExtension::VideoEnd {
                job: "j".into(),
                reply_text: "done".into()
            }
        );
        assert_eq!(
            parse(json!({"type":"failed","job":"j","code":"quota","message":"limit"})),
            FromExtension::Failed {
                job: "j".into(),
                code: "quota".into(),
                message: "limit".into(),
                reply_text: None
            }
        );
        assert_eq!(parse(json!({"type":"pong"})), FromExtension::Pong);
    }

    #[test]
    fn job_serializes_with_snake_case_type() {
        let v = serde_json::to_value(ToExtension::Job {
            job: "j".into(),
            prompt: "a cat".into(),
            aspect_ratio: Some("16:9".into()),
            duration_seconds: None,
            first_frame: None,
            timeout_ms: 900_000,
        })
        .unwrap();
        assert_eq!(
            v,
            json!({"type":"job","job":"j","prompt":"a cat","aspect_ratio":"16:9","timeout_ms":900000})
        );
        assert_eq!(
            serde_json::to_value(ToExtension::Ping).unwrap(),
            json!({"type":"ping"})
        );
    }
}
