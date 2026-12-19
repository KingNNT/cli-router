//! `IngestPort` over HTTP: `POST {server_url}/v1/usage/ingest` with the
//! virtual key as a bearer token.

use std::time::Duration;

use hub_api::{IngestRequest, IngestResponse, IngestRow};
use shared::application::errors::ApplicationError;

use crate::application::dto::CollectedRow;
use crate::application::ports::IngestPort;

pub struct HttpIngestClient {
    url: String,
    api_key: String,
    agent: ureq::Agent,
}

impl HttpIngestClient {
    pub fn new(server_url: &str, api_key: &str) -> Self {
        Self {
            url: format!("{}/v1/usage/ingest", server_url.trim_end_matches('/')),
            api_key: api_key.to_string(),
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(60))
                .build(),
        }
    }
}

fn wire(r: &CollectedRow) -> IngestRow {
    IngestRow {
        source: r.source.as_str().to_string(),
        source_message_id: r.source_message_id.clone(),
        session_id: r.session_id.clone(),
        project: r.project.clone(),
        model: r.model.as_str().to_string(),
        provider: r.provider.clone(),
        occurred_at_ms: r.occurred_at_ms,
        input_tokens: r.tokens.input.value(),
        output_tokens: r.tokens.output.value(),
        reasoning_tokens: r.tokens.reasoning.value(),
        cache_read_tokens: r.tokens.cache_read.value(),
        cache_write_tokens: r.tokens.cache_write.value(),
        source_cost_usd: r.source_cost_usd,
    }
}

fn fail(msg: String) -> ApplicationError {
    ApplicationError::Repository(msg.into())
}

impl IngestPort for HttpIngestClient {
    fn send(&self, machine_name: &str, rows: &[CollectedRow]) -> Result<usize, ApplicationError> {
        let body = IngestRequest {
            machine_name: machine_name.to_string(),
            rows: rows.iter().map(wire).collect(),
        };
        let resp = self
            .agent
            .post(&self.url)
            .set("Authorization", &format!("Bearer {}", self.api_key))
            .send_json(&body);
        match resp {
            Ok(r) => r
                .into_json::<IngestResponse>()
                .map(|b| b.accepted)
                .map_err(|e| fail(format!("{}: unreadable response: {e}", self.url))),
            Err(ureq::Error::Status(401 | 403, _)) => Err(ApplicationError::InvalidInput(
                "the hub refused the key: it is invalid, expired, or lacks usage.ingest".into(),
            )),
            Err(ureq::Error::Status(code, r)) => {
                let text = r.into_string().unwrap_or_default();
                Err(fail(format!("{} answered {code}: {text}", self.url)))
            }
            Err(e) => Err(fail(format!("{}: {e}", self.url))),
        }
    }
}
