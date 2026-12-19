//! Usage pushed by local collectors: validate, price, store, summarize.

use std::sync::Arc;

use hub_api::{
    CollectedTotalItem, CollectedUsageSummaryResponse, IngestRequest, IngestResponse, IngestRow,
};
use shared::application::ports::PricingRepository;

use crate::application::errors::ProxyError;
use crate::application::ports::CollectedUsagePort;
use crate::application::use_cases::handle_messages::price_tokens;
use crate::domain::collected_usage::{CollectedRow, CollectedTotal, UsageSourceKind};

/// Most rows one ingest request may carry.
pub const MAX_INGEST_ROWS: usize = 1000;
/// Longest accepted text field, in bytes.
const MAX_FIELD: usize = 1024;

pub struct CollectedUsage {
    store: Arc<dyn CollectedUsagePort>,
    pricing: Arc<dyn PricingRepository>,
}

fn bad(msg: impl Into<String>) -> ProxyError {
    ProxyError::BadRequest(msg.into())
}

fn field<'a>(row: usize, name: &str, v: &'a str, required: bool) -> Result<&'a str, ProxyError> {
    if required && v.trim().is_empty() {
        return Err(bad(format!("rows[{row}].{name} is empty")));
    }
    if v.len() > MAX_FIELD {
        return Err(bad(format!(
            "rows[{row}].{name} is longer than {MAX_FIELD} bytes"
        )));
    }
    Ok(v)
}

fn item(t: CollectedTotal) -> CollectedTotalItem {
    CollectedTotalItem {
        key: t.key,
        messages: t.messages,
        input_tokens: t.input_tokens,
        output_tokens: t.output_tokens,
        reasoning_tokens: t.reasoning_tokens,
        cache_read_tokens: t.cache_read_tokens,
        cache_write_tokens: t.cache_write_tokens,
        cost_usd: t.cost_usd,
    }
}

impl CollectedUsage {
    pub fn new(store: Arc<dyn CollectedUsagePort>, pricing: Arc<dyn PricingRepository>) -> Self {
        Self { store, pricing }
    }

    /// Validates the whole batch first, so a bad row writes nothing.
    pub async fn ingest(
        &self,
        user_id: i64,
        req: IngestRequest,
    ) -> Result<IngestResponse, ProxyError> {
        if req.rows.len() > MAX_INGEST_ROWS {
            return Err(bad(format!(
                "at most {MAX_INGEST_ROWS} rows per request, got {}",
                req.rows.len()
            )));
        }
        let machine = req.machine_name.trim();
        if machine.is_empty() || machine.len() > MAX_FIELD {
            return Err(bad("machine_name must be 1 to 1024 bytes"));
        }
        let rows = req
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| self.row(machine, i, r))
            .collect::<Result<Vec<_>, _>>()?;
        let accepted = self.store.upsert(Some(user_id), &rows).await?;
        Ok(IngestResponse { accepted })
    }

    fn row(&self, machine: &str, i: usize, r: &IngestRow) -> Result<CollectedRow, ProxyError> {
        let source = UsageSourceKind::parse(&r.source).ok_or_else(|| {
            bad(format!(
                "rows[{i}].source '{}' is not opencode, claude_code or codex",
                r.source
            ))
        })?;
        let id = field(i, "source_message_id", &r.source_message_id, true)?;
        let model = field(i, "model", &r.model, true)?;
        if let Some(c) = r.source_cost_usd
            && !(c.is_finite() && c >= 0.0)
        {
            return Err(bad(format!("rows[{i}].source_cost_usd must be >= 0")));
        }
        // Reasoning tokens are billed as output.
        let cost_usd = price_tokens(
            &self.pricing,
            model,
            r.input_tokens,
            r.output_tokens.saturating_add(r.reasoning_tokens),
            r.cache_read_tokens,
            r.cache_write_tokens,
        );
        Ok(CollectedRow {
            machine_name: machine.to_string(),
            source,
            source_message_id: id.to_string(),
            session_id: field(i, "session_id", &r.session_id, false)?.to_string(),
            project: field(i, "project", &r.project, false)?.to_string(),
            model: model.to_string(),
            provider: field(i, "provider", &r.provider, false)?.to_string(),
            occurred_at_ms: r.occurred_at_ms,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            reasoning_tokens: r.reasoning_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_write_tokens: r.cache_write_tokens,
            source_cost_usd: r.source_cost_usd,
            cost_usd,
        })
    }

    /// `user_id` `None` summarizes every user's rows.
    pub async fn summary(
        &self,
        from_ms: i64,
        to_ms: i64,
        user_id: Option<i64>,
    ) -> Result<CollectedUsageSummaryResponse, ProxyError> {
        let s = self.store.summarize(from_ms, to_ms, user_id).await?;
        Ok(CollectedUsageSummaryResponse {
            from_ms: s.from_ms,
            to_ms: s.to_ms,
            daily: s.daily.into_iter().map(item).collect(),
            models: s.models.into_iter().map(item).collect(),
            machines: s.machines.into_iter().map(item).collect(),
        })
    }
}
