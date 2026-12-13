//! Routing provider — selects an upstream provider per-request based on glob
//! matching on the body's `model` field. First match wins across rules.
//!
//! Two strategies per rule:
//! - **failover** (default) — always try `provider` first, then `fallback`
//!   in order on transport error or buffered 5xx.
//! - **round_robin** — rotate across all providers in the pool. On 429 or
//!   5xx, mark that provider as cooling down and try next.
//!
//! Cooldown tracking: each provider in a round-robin pool has a
//! `cooldown_until` timestamp. When a provider returns 429/5xx, it's marked
//! with `now + retry_after_ms`. The rotation skips cooling-down providers.
//! If all providers are cooling down, returns 429 to the client with the
//! shortest remaining cooldown as `Retry-After`.

use super::messages_protocol;
use crate::adapters::translation::stream_wrap;
use crate::adapters::translation::{anthropic_to_openai, openai_to_anthropic};
use crate::application::errors::ProxyError;
use crate::application::ports::{
    ApiFormat, Direction, FormatSupport, Provider, QuotaPort, UpstreamResponse, UsageParser,
};
use crate::config::{RoutingStrategy, WireFormat};
use crate::domain::UsageRecord;
use async_trait::async_trait;
use axum::http::HeaderMap;
use bytes::Bytes;
use globset::{Glob, GlobMatcher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tokio::sync::Semaphore;

/// Default cooldown when upstream doesn't send Retry-After (seconds).
const DEFAULT_COOLDOWN_SECS: u64 = 60;

/// Response header naming the provider (config name) that served a request.
pub const PROVIDER_HEADER: &str = "x-cli-router-provider";
/// Response header naming the model actually sent upstream.
pub const MODEL_HEADER: &str = "x-cli-router-model";

/// Stamp the serving provider and upstream model onto a response: both as
/// client-visible headers and as `provider_id` (quota and request log key).
fn annotate(mut resp: UpstreamResponse, provider: &str, model: &str) -> UpstreamResponse {
    let (headers, provider_id) = match &mut resp {
        UpstreamResponse::Buffered {
            headers,
            provider_id,
            ..
        }
        | UpstreamResponse::Streaming {
            headers,
            provider_id,
            ..
        } => (headers, provider_id),
    };
    if let Ok(v) = axum::http::HeaderValue::from_str(provider) {
        headers.insert(PROVIDER_HEADER, v);
    }
    if let Ok(v) = axum::http::HeaderValue::from_str(model) {
        headers.insert(MODEL_HEADER, v);
    }
    *provider_id = provider.to_string();
    resp
}

// ── Route ──────────────────────────────────────────────────────────────────────

struct Route {
    matcher: GlobMatcher,
    strategy: RoutingStrategy,
    /// Ordered pool of providers: index 0 is `provider`, rest are `fallback`.
    pool: Vec<PoolEntry>,
}

/// Default max concurrent requests per provider when a provider does not set
/// its own `max_concurrent`. High enough to let bursts from several opencode
/// instances flow without churning, while still capping a single misbehaving
/// upstream. Override per-provider via config when an upstream needs a tighter
/// or looser bound.
const DEFAULT_MAX_CONCURRENT: usize = 64;

/// How one model target drives its credential: the thinking patch to inject
/// per wire format and an optional forced wire format. The default changes
/// nothing, which is what rule pools and bare namespace targets use.
#[derive(Clone, Default)]
pub struct TargetSettings {
    pub thinking_anthropic: Option<super::thinking::ThinkingInjection>,
    pub thinking_openai: Option<super::thinking::ThinkingInjection>,
    pub format: Option<WireFormat>,
}

/// One pool member to register with the builder.
pub struct TargetSpec {
    /// Credential name from config. Keys quota, concurrency and attribution.
    pub id: String,
    pub leaf: Arc<dyn Provider>,
    /// Upstream model override. `None` sends the client's model.
    pub model: Option<String>,
    pub settings: TargetSettings,
}

/// What a `credential/model` request inherits when the model list already says
/// how `credential` serves models matching `matcher`.
struct InheritedSettings {
    credential: String,
    matcher: GlobMatcher,
    settings: TargetSettings,
}

struct PoolEntry {
    provider: Arc<dyn Provider>,
    /// Provider name from config. Keys quota, concurrency and attribution.
    id: String,
    /// Upstream model override (alias targets). `None` sends the client's model.
    model: Option<String>,
    /// Affinity identity: `id`, or `id/model` for alias targets so two targets
    /// on one provider score independently.
    affinity_id: String,
    /// Per-target thinking patch and forced wire format.
    settings: TargetSettings,
    /// Epoch millis when cooldown expires. 0 = healthy.
    cooldown_until: AtomicU64,
    /// Limits in-flight upstream requests. Prevents thundering herd and helps
    /// stay within per-provider rate limits proactively.
    semaphore: Arc<Semaphore>,
}

impl PoolEntry {
    #[cfg(test)]
    fn with_concurrency(provider: Arc<dyn Provider>, id: String, max: usize) -> Self {
        Self::targeting(provider, id, None, Arc::new(Semaphore::new(max)))
    }

    fn targeting(
        provider: Arc<dyn Provider>,
        id: String,
        model: Option<String>,
        semaphore: Arc<Semaphore>,
    ) -> Self {
        let affinity_id = match &model {
            Some(m) => format!("{id}/{m}"),
            None => id.clone(),
        };
        Self {
            provider,
            id,
            model,
            affinity_id,
            settings: TargetSettings::default(),
            cooldown_until: AtomicU64::new(0),
            semaphore,
        }
    }

    fn with_settings(mut self, settings: TargetSettings) -> Self {
        self.settings = settings;
        self
    }

    fn is_cooling_down(&self) -> bool {
        let until = self.cooldown_until.load(Ordering::Relaxed);
        if until == 0 {
            return false;
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if now_ms >= until {
            // Cooldown expired, clear it.
            self.cooldown_until.store(0, Ordering::Relaxed);
            return false;
        }
        true
    }

    fn set_cooldown(&self, duration_ms: u64) {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.cooldown_until
            .store(now_ms + duration_ms, Ordering::Relaxed);
    }

    fn remaining_cooldown_ms(&self) -> u64 {
        let until = self.cooldown_until.load(Ordering::Relaxed);
        if until == 0 {
            return 0;
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        until.saturating_sub(now_ms)
    }
}

impl super::affinity::PoolMember for PoolEntry {
    // Affinity identity, not the provider name: alias targets sharing a
    // provider must score independently.
    #[allow(clippy::misnamed_getters)]
    fn id(&self) -> &str {
        &self.affinity_id
    }

    fn healthy(&self) -> bool {
        !self.is_cooling_down()
    }
}

impl TargetSettings {
    /// Narrow the formats a leaf offers to the forced wire format. A format
    /// the leaf has no endpoint for is ignored rather than black-holing the
    /// model. `Responses` is an OpenAI-path detail: routing only needs OpenAI.
    fn narrow(&self, base: FormatSupport) -> FormatSupport {
        match self.format {
            Some(WireFormat::Anthropic) if base.anthropic => FormatSupport {
                anthropic: true,
                openai: false,
            },
            Some(WireFormat::OpenAi | WireFormat::Responses) if base.openai => FormatSupport {
                anthropic: false,
                openai: true,
            },
            _ => base,
        }
    }
}

/// A request ready to send to one leaf.
struct Prepared<'p> {
    direction: Direction,
    format: ApiFormat,
    path: &'p str,
    body: Bytes,
    /// Send through the leaf's Responses endpoint instead of Chat Completions.
    responses: bool,
}

// ── RoutingProvider ────────────────────────────────────────────────────────────

/// Split `model` on the first `/`. Returns `Some((namespace, bare_model))`
/// if a `/` is present, `None` otherwise.
fn split_namespace(model: &str) -> Option<(&str, &str)> {
    let idx = model.find('/')?;
    Some((&model[..idx], &model[idx + 1..]))
}

/// Replace the `"model"` field in a JSON body with `new_model`, returning
/// the re-serialized body bytes.
fn rewrite_model_in_body(body: &[u8], new_model: &str) -> Result<Vec<u8>, String> {
    let mut value: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| format!("invalid json: {e}"))?;
    value["model"] = serde_json::Value::String(new_model.to_string());
    serde_json::to_vec(&value).map_err(|e| format!("json serialize: {e}"))
}

pub struct RoutingProvider {
    rules: Vec<Route>,
    /// Model aliases by exact name; checked before namespaces and rules.
    aliases: std::collections::HashMap<String, Route>,
    /// Counter for round-robin rotation. Incremented per request.
    rr_counter: AtomicUsize,
    /// Name → provider map for namespace routing (e.g. "zai" → its `UpstreamProvider`).
    leaves: std::collections::HashMap<String, Arc<dyn Provider>>,
    /// Settings a namespace request inherits, in model-list order.
    inherited: Vec<InheritedSettings>,
    /// Conversation-affinity config. Controls sticky rendezvous hashing.
    affinity: crate::config::AffinityConfig,
    /// Quota enforcement — checked per leaf provider before forwarding.
    quota: Arc<dyn QuotaPort>,
    /// Retries and per-attempt timeout.
    settings: crate::config::RouterSettings,
}

impl RoutingProvider {
    pub fn builder() -> RoutingProviderBuilder {
        RoutingProviderBuilder::default()
    }

    fn select(&self, model: &str) -> Option<&Route> {
        self.rules.iter().find(|r| r.matcher.is_match(model))
    }

    /// If `model` contains a namespace prefix (e.g. "zai/glm-5"), look up
    /// the provider by name. Returns the provider and the bare model name.
    fn resolve_provider<'a>(
        &'a self,
        model: &'a str,
    ) -> Option<(&'a str, &'a Arc<dyn Provider>, &'a str)> {
        let (namespace, bare_model) = split_namespace(model)?;
        let provider = self.leaves.get(namespace)?;
        Some((namespace, provider, bare_model))
    }

    /// The settings `credential/bare_model` inherits: those of the first
    /// model-list target (list order) on `credential` whose model name matches
    /// `bare_model`. Defaults when no entry says how to serve it.
    fn inherited_settings(&self, credential: &str, bare_model: &str) -> TargetSettings {
        self.inherited
            .iter()
            .find(|i| i.credential == credential && i.matcher.is_match(bare_model))
            .map(|i| i.settings.clone())
            .unwrap_or_default()
    }
}

pub struct RoutingProviderBuilder {
    rules: Vec<Route>,
    aliases: std::collections::HashMap<String, Route>,
    /// One semaphore per provider name, shared by every pool entry for it, so
    /// `max_concurrent` caps the provider as a whole.
    semaphores: std::collections::HashMap<String, Arc<Semaphore>>,
    leaves: std::collections::HashMap<String, Arc<dyn Provider>>,
    inherited: Vec<InheritedSettings>,
    affinity: crate::config::AffinityConfig,
    quota: Arc<dyn QuotaPort>,
    settings: crate::config::RouterSettings,
    /// Per-provider concurrency overrides, keyed by provider name. Providers
    /// absent from the map fall back to `DEFAULT_MAX_CONCURRENT`. Must be set
    /// via `.concurrency(...)` *before* any `.rule(...)` call to take effect.
    concurrency: std::collections::HashMap<String, usize>,
}

impl Default for RoutingProviderBuilder {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            aliases: std::collections::HashMap::new(),
            semaphores: std::collections::HashMap::new(),
            leaves: std::collections::HashMap::new(),
            inherited: Vec::new(),
            affinity: Default::default(),
            quota: Arc::new(crate::adapters::quota::NoopQuota),
            settings: Default::default(),
            concurrency: std::collections::HashMap::new(),
        }
    }
}

impl RoutingProviderBuilder {
    /// Set the name→provider map for namespace routing.
    pub fn leaves(mut self, leaves: std::collections::HashMap<String, Arc<dyn Provider>>) -> Self {
        self.leaves = leaves;
        self
    }

    pub fn affinity(mut self, affinity: crate::config::AffinityConfig) -> Self {
        self.affinity = affinity;
        self
    }

    pub fn quota(mut self, quota: Arc<dyn QuotaPort>) -> Self {
        self.quota = quota;
        self
    }

    /// Retry and timeout settings for upstream calls.
    pub fn router(mut self, settings: crate::config::RouterSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Set per-provider concurrency overrides (provider name → max in-flight).
    /// Call this *before* `.rule(...)` so each pool entry picks up its limit.
    pub fn concurrency(mut self, map: std::collections::HashMap<String, usize>) -> Self {
        self.concurrency = map;
        self
    }

    /// Resolve the configured concurrency for `name`, falling back to the
    /// routing default. A configured `0` is treated as the default (a zero-permit
    /// semaphore would deadlock the provider).
    fn concurrency_for(&self, name: &str) -> usize {
        match self.concurrency.get(name).copied() {
            Some(n) if n > 0 => n,
            _ => DEFAULT_MAX_CONCURRENT,
        }
    }

    pub fn rule(
        self,
        pattern: &str,
        strategy: RoutingStrategy,
        primary: Arc<dyn Provider>,
        fallback: Vec<Arc<dyn Provider>>,
    ) -> Result<Self, globset::Error> {
        let chain = std::iter::once(primary)
            .chain(fallback)
            .map(|p| (p.name().to_string(), p))
            .collect();
        self.rule_named(pattern, strategy, chain)
    }

    /// Add a rule whose pool members are identified by their config names
    /// (the first entry is the primary). The name — not the leaf's `name()`,
    /// which is a kind label for some providers — keys quota, concurrency,
    /// affinity and request attribution.
    pub fn rule_named(
        self,
        pattern: &str,
        strategy: RoutingStrategy,
        chain: Vec<(String, Arc<dyn Provider>)>,
    ) -> Result<Self, globset::Error> {
        let targets = chain
            .into_iter()
            .map(|(id, leaf)| TargetSpec {
                id,
                leaf,
                model: None,
                settings: TargetSettings::default(),
            })
            .collect();
        self.wildcard_model(pattern, strategy, targets)
    }

    /// Add a model alias served by `targets` — `(provider config name, leaf,
    /// upstream model)` in order. A later alias with the same name replaces
    /// an earlier one.
    pub fn alias(
        self,
        name: &str,
        strategy: RoutingStrategy,
        targets: Vec<(String, Arc<dyn Provider>, String)>,
    ) -> Self {
        let targets = targets
            .into_iter()
            .map(|(id, leaf, model)| TargetSpec {
                id,
                leaf,
                model: Some(model),
                settings: TargetSettings::default(),
            })
            .collect();
        self.exact_model(name, strategy, targets)
    }

    /// Add a model matched by its exact name, checked before namespaces and
    /// wildcards. A later model with the same name replaces an earlier one.
    pub fn exact_model(
        mut self,
        name: &str,
        strategy: RoutingStrategy,
        targets: Vec<TargetSpec>,
    ) -> Self {
        let pool = self.pool(targets);
        let matcher = Glob::new(&globset::escape(name))
            .expect("an escaped literal is a valid glob")
            .compile_matcher();
        self.aliases.insert(
            name.to_string(),
            Route {
                matcher,
                strategy,
                pool,
            },
        );
        self
    }

    /// Add a model matched by glob `pattern`. Wildcards are tried in the order
    /// they are added; the first match wins.
    pub fn wildcard_model(
        mut self,
        pattern: &str,
        strategy: RoutingStrategy,
        targets: Vec<TargetSpec>,
    ) -> Result<Self, globset::Error> {
        let matcher = Glob::new(pattern)?.compile_matcher();
        let pool = self.pool(targets);
        self.rules.push(Route {
            matcher,
            strategy,
            pool,
        });
        Ok(self)
    }

    /// Record that `credential/<model>` requests for models matching
    /// `model_glob` inherit `settings`. The first registration for a given
    /// credential and model wins, so register in model-list order.
    pub fn inherit_for_namespace(
        mut self,
        credential: &str,
        model_glob: &str,
        settings: TargetSettings,
    ) -> Result<Self, globset::Error> {
        self.inherited.push(InheritedSettings {
            credential: credential.to_string(),
            matcher: Glob::new(model_glob)?.compile_matcher(),
            settings,
        });
        Ok(self)
    }

    fn pool(&mut self, targets: Vec<TargetSpec>) -> Vec<PoolEntry> {
        targets
            .into_iter()
            .map(|t| {
                let sem = self.semaphore_for(&t.id);
                PoolEntry::targeting(t.leaf, t.id, t.model, sem).with_settings(t.settings)
            })
            .collect()
    }

    fn semaphore_for(&mut self, name: &str) -> Arc<Semaphore> {
        let max = self.concurrency_for(name);
        self.semaphores
            .entry(name.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(max)))
            .clone()
    }

    pub fn build(self) -> RoutingProvider {
        RoutingProvider {
            rules: self.rules,
            aliases: self.aliases,
            rr_counter: AtomicUsize::new(0),
            leaves: self.leaves,
            inherited: self.inherited,
            affinity: self.affinity,
            quota: self.quota,
            settings: self.settings,
        }
    }
}

// Routing accepts both client formats at the top; the leaf provider's
// `supported_formats()` is what matters for translation, selected per-entry
// inside messages_protocol after routing has picked a leaf.
#[async_trait]
impl Provider for RoutingProvider {
    fn name(&self) -> &str {
        "router"
    }

    fn supported_formats(&self) -> FormatSupport {
        FormatSupport::both()
    }

    fn parse_model(&self, body: &[u8]) -> Result<String, String> {
        messages_protocol::parse_model(body)
    }

    fn parse_model_and_stream(&self, body: &[u8]) -> Result<(String, bool), String> {
        messages_protocol::parse_model_and_stream(body)
    }

    fn usage_parser(&self) -> Box<dyn UsageParser> {
        messages_protocol::usage_parser()
    }

    fn parse_usage_json(&self, body: &[u8]) -> Result<UsageRecord, String> {
        messages_protocol::parse_usage_json(body)
    }

    fn usage_parser_openai(&self) -> Box<dyn UsageParser> {
        messages_protocol::openai_usage_parser()
    }

    fn parse_usage_json_openai(&self, body: &[u8]) -> Result<UsageRecord, String> {
        messages_protocol::parse_openai_usage_json(body)
    }

    async fn forward(
        &self,
        path: &str,
        headers: &HeaderMap,
        body: Bytes,
        streaming: bool,
    ) -> Result<UpstreamResponse, ProxyError> {
        self.route(ApiFormat::Anthropic, path, headers, body, streaming)
            .await
    }

    async fn forward_openai(
        &self,
        path: &str,
        headers: &HeaderMap,
        body: Bytes,
        streaming: bool,
    ) -> Result<UpstreamResponse, ProxyError> {
        self.route(ApiFormat::OpenAI, path, headers, body, streaming)
            .await
    }
}

impl RoutingProvider {
    /// Route the request, retrying transient failures up to
    /// `settings.num_retries` times with capped exponential backoff.
    async fn route(
        &self,
        client_format: ApiFormat,
        path: &str,
        headers: &HeaderMap,
        body: Bytes,
        streaming: bool,
    ) -> Result<UpstreamResponse, ProxyError> {
        let mut attempt: u32 = 0;
        loop {
            let result = self
                .route_once(client_format, path, headers, body.clone(), streaming)
                .await;
            if attempt >= self.settings.num_retries {
                return result;
            }
            let Some(delay) = retry_delay(&result, attempt) else {
                return result;
            };
            tracing::warn!(
                target: "routing",
                attempt = attempt + 1,
                delay_ms = delay.as_millis() as u64,
                outcome = %describe(&result),
                "retrying transient upstream failure"
            );
            tokio::time::sleep(delay).await;
            attempt += 1;
        }
    }

    /// Resolve the request's model to a provider (alias, namespace, then glob
    /// rule) and forward it once, translating between the client's and the
    /// leaf's wire formats as needed.
    async fn route_once(
        &self,
        client_format: ApiFormat,
        path: &str,
        headers: &HeaderMap,
        body: Bytes,
        streaming: bool,
    ) -> Result<UpstreamResponse, ProxyError> {
        let model = messages_protocol::parse_model(&body).map_err(ProxyError::BadRequest)?;

        // Aliases match the exact name first, so an alias may contain `/` or
        // shadow a glob rule.
        if let Some(route) = self.aliases.get(&model) {
            return self
                .dispatch(route, &model, path, headers, body, streaming, client_format)
                .await;
        }

        // Namespace routing: `provider/model` goes straight to the named provider.
        if let Some((namespace, _)) = split_namespace(&model) {
            let Some((namespace, provider, bare_model)) = self.resolve_provider(&model) else {
                return Err(ProxyError::BadRequest(format!(
                    "unknown provider namespace '{namespace}'"
                )));
            };
            self.check_quota(namespace)?;
            let rewritten = Bytes::from(
                rewrite_model_in_body(&body, bare_model).map_err(ProxyError::BadRequest)?,
            );
            let settings = self.inherited_settings(namespace, bare_model);
            let plan = Self::prepare(
                provider.as_ref(),
                &settings,
                client_format,
                bare_model,
                path,
                &rewritten,
            )?;
            let direction = plan.direction;
            tracing::debug!(
                target: "routing",
                model = %model,
                provider = namespace,
                bare_model = %bare_model,
                direction = direction.as_label().unwrap_or("passthrough"),
                native_path = plan.path,
                "namespace route"
            );
            let raw = self
                .send(namespace, provider.as_ref(), plan, headers, streaming)
                .await?;
            let resp = Self::translate_upstream_response(raw, direction)?;
            return Ok(annotate(resp, namespace, bare_model));
        }

        let route = self.select(&model).ok_or_else(|| {
            ProxyError::BadRequest(format!("no routing rule matches model '{model}'"))
        })?;
        self.dispatch(route, &model, path, headers, body, streaming, client_format)
            .await
    }

    /// Forward through `route`'s pool according to its strategy.
    #[allow(clippy::too_many_arguments)]
    async fn dispatch(
        &self,
        route: &Route,
        model: &str,
        path: &str,
        headers: &HeaderMap,
        body: Bytes,
        streaming: bool,
        client_format: ApiFormat,
    ) -> Result<UpstreamResponse, ProxyError> {
        match route.strategy {
            RoutingStrategy::Failover => {
                self.forward_failover(route, model, path, headers, body, streaming, client_format)
                    .await
            }
            RoutingStrategy::RoundRobin => {
                self.forward_round_robin(
                    route,
                    model,
                    path,
                    headers,
                    body,
                    streaming,
                    client_format,
                )
                .await
            }
        }
    }

    /// The model and body to send to `entry`: its alias target model (body
    /// rewritten) or the client's own.
    fn target<'e>(
        entry: &'e PoolEntry,
        model: &'e str,
        body: &Bytes,
    ) -> Result<(&'e str, Bytes), ProxyError> {
        match &entry.model {
            Some(target) => {
                let rewritten =
                    rewrite_model_in_body(body, target).map_err(ProxyError::BadRequest)?;
                Ok((target.as_str(), Bytes::from(rewritten)))
            }
            None => Ok((model, body.clone())),
        }
    }

    /// Pick the translation direction and upstream format for `model` on
    /// `provider`, translate the path and body accordingly, and inject the
    /// target's thinking patch for the format actually sent.
    fn prepare<'p>(
        provider: &dyn Provider,
        settings: &TargetSettings,
        client_format: ApiFormat,
        model: &str,
        path: &'p str,
        body: &Bytes,
    ) -> Result<Prepared<'p>, ProxyError> {
        let (direction, format) = Self::select_direction(
            client_format,
            settings.narrow(provider.supported_formats_for(model)),
        );
        let native_path = Self::translate_path(path, direction);
        let mut send_body = Self::translate_request(body, direction)?;
        let thinking = match format {
            ApiFormat::Anthropic => &settings.thinking_anthropic,
            ApiFormat::OpenAI => &settings.thinking_openai,
        };
        if let Some(injection) = thinking {
            send_body = injection.apply(send_body);
        }
        // `/chat/completions` is the only path a chat request arrives on;
        // sibling endpoints (e.g. `count_tokens`) must never become a billed
        // `/responses` generation.
        let responses = settings.format == Some(WireFormat::Responses)
            && format == ApiFormat::OpenAI
            && native_path == "/chat/completions";
        Ok(Prepared {
            direction,
            format,
            path: native_path,
            body: send_body,
            responses,
        })
    }

    /// Call the leaf through the method matching its native `format`,
    /// bounded by `settings.request_timeout_secs` (until response headers; a
    /// stream that has started is governed by the stream idle timeout).
    async fn send(
        &self,
        name: &str,
        provider: &dyn Provider,
        plan: Prepared<'_>,
        headers: &HeaderMap,
        streaming: bool,
    ) -> Result<UpstreamResponse, ProxyError> {
        let Prepared {
            format,
            path,
            body,
            responses,
            ..
        } = plan;
        let call = async {
            match format {
                ApiFormat::Anthropic => provider.forward(path, headers, body, streaming).await,
                ApiFormat::OpenAI if responses => {
                    provider.forward_responses(headers, body, streaming).await
                }
                ApiFormat::OpenAI => {
                    provider
                        .forward_openai(path, headers, body, streaming)
                        .await
                }
            }
        };
        let Some(secs) = self.settings.request_timeout_secs else {
            return call.await;
        };
        tokio::time::timeout(std::time::Duration::from_secs(secs), call)
            .await
            .unwrap_or_else(|_| {
                Err(ProxyError::UpstreamTimeout {
                    provider: name.to_string(),
                    secs,
                })
            })
    }

    /// Translate a request body from `client_format` to the provider's native format.
    /// Returns `(translated_body, direction)`. For `Passthrough` the original body is returned.
    fn translate_request(body: &Bytes, direction: Direction) -> Result<Bytes, ProxyError> {
        match direction {
            Direction::Passthrough => Ok(body.clone()),
            Direction::AnthropicToOpenAI => {
                let translated = anthropic_to_openai::request::translate(body)?;
                Ok(Bytes::from(translated))
            }
            Direction::OpenAIToAnthropic => {
                let translated = openai_to_anthropic::request::translate(body)?;
                Ok(Bytes::from(translated))
            }
        }
    }

    /// Translate a buffered response body from the provider's native format back to `client_format`.
    fn translate_response_buffered(
        body: &Bytes,
        direction: Direction,
    ) -> Result<Bytes, ProxyError> {
        match direction {
            Direction::Passthrough => Ok(body.clone()),
            Direction::AnthropicToOpenAI => {
                // upstream was OpenAI, translate back to Anthropic for client
                let translated = anthropic_to_openai::response::translate(body)?;
                Ok(Bytes::from(translated))
            }
            Direction::OpenAIToAnthropic => {
                // upstream was Anthropic, translate back to OpenAI for client
                let translated = openai_to_anthropic::response::translate(body)?;
                Ok(Bytes::from(translated))
            }
        }
    }

    /// Translate an `UpstreamResponse` according to `direction`.
    /// For streaming, wraps the byte stream with the appropriate FSM wrapper.
    fn translate_upstream_response(
        resp: UpstreamResponse,
        direction: Direction,
    ) -> Result<UpstreamResponse, ProxyError> {
        let direction_label = direction.as_label().map(str::to_string);
        match direction {
            Direction::Passthrough => Ok(resp),
            Direction::AnthropicToOpenAI => match resp {
                UpstreamResponse::Buffered {
                    status,
                    headers,
                    body,
                    provider_id,
                    ..
                } => {
                    let translated_body = Self::translate_response_buffered(&body, direction)?;
                    Ok(UpstreamResponse::Buffered {
                        status,
                        headers,
                        body: translated_body,
                        provider_id,
                        translation_direction: direction_label,
                    })
                }
                UpstreamResponse::Streaming {
                    status,
                    headers,
                    body,
                    provider_id,
                    ..
                } => Ok(UpstreamResponse::Streaming {
                    status,
                    headers,
                    body: stream_wrap::wrap_openai_to_anthropic(body),
                    provider_id,
                    translation_direction: direction_label,
                }),
            },
            Direction::OpenAIToAnthropic => match resp {
                UpstreamResponse::Buffered {
                    status,
                    headers,
                    body,
                    provider_id,
                    ..
                } => {
                    let translated_body = Self::translate_response_buffered(&body, direction)?;
                    Ok(UpstreamResponse::Buffered {
                        status,
                        headers,
                        body: translated_body,
                        provider_id,
                        translation_direction: direction_label,
                    })
                }
                UpstreamResponse::Streaming {
                    status,
                    headers,
                    body,
                    provider_id,
                    ..
                } => Ok(UpstreamResponse::Streaming {
                    status,
                    headers,
                    body: stream_wrap::wrap_anthropic_to_openai(body),
                    provider_id,
                    translation_direction: direction_label,
                }),
            },
        }
    }

    /// Translate the HTTP path to match the leaf provider's native format.
    /// When crossing format boundaries, `/v1/messages` ↔ `/chat/completions`.
    fn translate_path(path: &str, direction: Direction) -> &str {
        match direction {
            Direction::Passthrough => path,
            Direction::AnthropicToOpenAI => match path {
                "/v1/messages" => "/chat/completions",
                _ => path,
            },
            Direction::OpenAIToAnthropic => match path {
                "/chat/completions" => "/v1/messages",
                _ => path,
            },
        }
    }

    /// Given the client's format and a provider's capability, pick the
    /// upstream format (passthrough when supported, otherwise the provider's
    /// sole supported format) and the translation direction to apply.
    fn select_direction(client_format: ApiFormat, sup: FormatSupport) -> (Direction, ApiFormat) {
        let upstream_format = if sup.has(client_format) {
            client_format
        } else {
            sup.sole()
        };
        (
            Direction::from_pair(client_format, upstream_format),
            upstream_format,
        )
    }

    /// Pre-flight quota check for a leaf provider. Returns `Err(QuotaExceeded)`
    /// when the quota is exhausted, logs a warning on `Warn`, and is a no-op on `Ok`.
    fn check_quota(&self, provider_id: &str) -> Result<(), ProxyError> {
        match self.quota.check(provider_id) {
            crate::domain::quota::QuotaCheck::Ok => Ok(()),
            crate::domain::quota::QuotaCheck::Warn { metric, used_pct } => {
                tracing::warn!(
                    provider = %provider_id,
                    metric,
                    used_pct,
                    "quota approaching limit"
                );
                Ok(())
            }
            crate::domain::quota::QuotaCheck::Reject {
                metric,
                retry_after_ms,
            } => Err(ProxyError::QuotaExceeded {
                provider: provider_id.to_string(),
                metric,
                retry_after_ms,
            }),
        }
    }

    /// Return pool indices in the order they should be attempted.
    ///
    /// Sticky path: if affinity is enabled and a hash can be derived from the
    /// request, sort indices by rendezvous score (highest first).
    /// Fallback: standard round-robin starting from the next counter slot.
    fn compute_attempt_order(
        &self,
        pool: &[PoolEntry],
        headers: &HeaderMap,
        body: &[u8],
    ) -> Vec<usize> {
        let pool_size = pool.len();
        if pool_size == 0 {
            return vec![];
        }

        if self.affinity.enabled
            && let Some(hash) =
                super::affinity::affinity_hash(headers, body, &self.affinity.headers)
        {
            let mut scored: Vec<(usize, u64)> = pool
                .iter()
                .enumerate()
                .map(|(i, e)| (i, super::affinity::score_for(&e.affinity_id, hash)))
                .collect();
            scored.sort_by_key(|b| std::cmp::Reverse(b.1));
            return scored.into_iter().map(|(i, _)| i).collect();
        }

        // Fallback: round-robin from the next counter slot.
        let start = self.rr_counter.fetch_add(1, Ordering::Relaxed) % pool_size;
        (0..pool_size)
            .map(|offset| (start + offset) % pool_size)
            .collect()
    }

    /// Failover: try pool[0] first, then pool[1..] on 5xx/error.
    /// `client_format` is the API format the client used (Anthropic or OpenAI).
    /// `model` is the model going upstream — leaves may serve it in a narrower
    /// set of formats than they advertise overall.
    #[allow(clippy::too_many_arguments)]
    async fn forward_failover(
        &self,
        route: &Route,
        model: &str,
        path: &str,
        headers: &HeaderMap,
        body: Bytes,
        streaming: bool,
        client_format: ApiFormat,
    ) -> Result<UpstreamResponse, ProxyError> {
        let total = route.pool.len();
        let mut last_err: Option<ProxyError> = None;

        for (i, entry) in route.pool.iter().enumerate() {
            let attempt_name = entry.provider.name();
            // Pre-flight quota check against the leaf provider's config name.
            if let Err(e) = self.check_quota(&entry.id) {
                if i + 1 == total {
                    return Err(e);
                }
                last_err = Some(e);
                continue;
            }

            // Acquire concurrency permit — limits in-flight requests to this provider.
            let _permit = match entry.semaphore.try_acquire() {
                Ok(p) => p,
                Err(_) => {
                    tracing::warn!(
                        provider = attempt_name,
                        "concurrency limit reached; trying next fallback"
                    );
                    if i + 1 == total {
                        return Err(ProxyError::UpstreamRateLimited {
                            retry_after_secs: 5,
                            message: format!("provider '{attempt_name}' concurrency limit reached"),
                        });
                    }
                    continue;
                }
            };

            let (model, body) = Self::target(entry, model, &body)?;
            let plan = Self::prepare(
                entry.provider.as_ref(),
                &entry.settings,
                client_format,
                model,
                path,
                &body,
            )?;
            let direction = plan.direction;
            let raw_resp = self
                .send(&entry.id, entry.provider.as_ref(), plan, headers, streaming)
                .await;

            match raw_resp {
                Ok(UpstreamResponse::Buffered {
                    status,
                    headers: resp_headers,
                    body: resp_body,
                    provider_id,
                    ..
                }) if status >= 500 => {
                    let preview =
                        String::from_utf8_lossy(&resp_body[..resp_body.len().min(200)]).to_string();
                    tracing::warn!(
                        provider = attempt_name,
                        status,
                        body = %preview,
                        attempt = i,
                        "upstream 5xx; trying next fallback"
                    );
                    if i + 1 == total {
                        // Return the last 5xx — apply translation anyway so the client
                        // gets the shape it expects.
                        let translated = Self::translate_upstream_response(
                            UpstreamResponse::Buffered {
                                status,
                                headers: resp_headers,
                                body: resp_body,
                                provider_id,
                                translation_direction: None,
                            },
                            direction,
                        )
                        .unwrap_or_else(|_| UpstreamResponse::Buffered {
                            status: 502,
                            headers: HeaderMap::new(),
                            body: Bytes::from_static(
                                b"{\"error\":{\"type\":\"translation_error\"}}",
                            ),
                            provider_id: attempt_name.to_string(),
                            translation_direction: None,
                        });
                        return Ok(annotate(translated, &entry.id, model));
                    }
                    continue;
                }
                Ok(other) => {
                    let resp = Self::translate_upstream_response(other, direction)?;
                    return Ok(annotate(resp, &entry.id, model));
                }
                Err(e) => {
                    tracing::warn!(
                        provider = attempt_name,
                        error = %e,
                        attempt = i,
                        "upstream error; trying next fallback"
                    );
                    last_err = Some(e);
                    continue;
                }
            }
        }

        Err(last_err.unwrap_or_else(|| ProxyError::BadRequest("routing chain exhausted".into())))
    }

    /// Round-robin: rotate across pool, skip cooling-down providers,
    /// set cooldown on 429/5xx.
    /// `client_format` is the API format the client used (Anthropic or OpenAI).
    /// `model` is the model going upstream — see [`Self::forward_failover`].
    #[allow(clippy::too_many_arguments)]
    async fn forward_round_robin(
        &self,
        route: &Route,
        model: &str,
        path: &str,
        headers: &HeaderMap,
        body: Bytes,
        streaming: bool,
        client_format: ApiFormat,
    ) -> Result<UpstreamResponse, ProxyError> {
        let pool_size = route.pool.len();
        let order = self.compute_attempt_order(&route.pool, headers, &body);

        for (pos, &idx) in order.iter().enumerate() {
            let entry = &route.pool[idx];
            // Cooling down the last usable entry would only turn its real
            // failure into a synthetic "all rate-limited" 429 (and block the
            // router's own retry), so the last one returns its failure as is.
            let others_left = order[pos + 1..]
                .iter()
                .any(|&j| !route.pool[j].is_cooling_down());
            let attempt_name = entry.provider.name();

            // Skip if cooling down.
            if entry.is_cooling_down() {
                tracing::debug!(
                    provider = attempt_name,
                    idx,
                    "skipping cooling-down provider"
                );
                continue;
            }

            // Pre-flight quota check against the leaf provider's config name.
            if let Err(e) = self.check_quota(&entry.id) {
                tracing::debug!(provider = %entry.id, "skipping quota-exceeded provider in round-robin");
                let _ = e; // try next provider
                continue;
            }

            // Acquire concurrency permit — limits in-flight requests.
            let _permit = match entry.semaphore.try_acquire() {
                Ok(p) => p,
                Err(_) => {
                    tracing::debug!(
                        provider = attempt_name,
                        idx,
                        "skipping concurrency-limited provider"
                    );
                    continue;
                }
            };

            let (model, body) = Self::target(entry, model, &body)?;
            let plan = Self::prepare(
                entry.provider.as_ref(),
                &entry.settings,
                client_format,
                model,
                path,
                &body,
            )?;
            let direction = plan.direction;
            let raw_resp = self
                .send(&entry.id, entry.provider.as_ref(), plan, headers, streaming)
                .await;

            match raw_resp {
                Ok(UpstreamResponse::Buffered {
                    status,
                    headers: resp_headers,
                    ..
                }) if status == 429 => {
                    let cooldown_ms = extract_retry_after_ms(&resp_headers) * 1000;
                    tracing::warn!(
                        provider = attempt_name,
                        status,
                        cooldown_secs = cooldown_ms / 1000,
                        "upstream 429 (rate limited); cooling down"
                    );
                    entry.set_cooldown(cooldown_ms);
                    continue;
                }
                Ok(UpstreamResponse::Buffered {
                    status,
                    body: ref resp_body,
                    ..
                }) if status >= 500 && others_left => {
                    let preview =
                        String::from_utf8_lossy(&resp_body[..resp_body.len().min(200)]).to_string();
                    tracing::warn!(
                        provider = attempt_name,
                        status,
                        body = %preview,
                        "upstream 5xx; cooling down"
                    );
                    entry.set_cooldown(DEFAULT_COOLDOWN_SECS * 1000);
                    continue;
                }
                Ok(other) => {
                    let resp = Self::translate_upstream_response(other, direction)?;
                    return Ok(annotate(resp, &entry.id, model));
                }
                Err(e) if others_left => {
                    tracing::warn!(
                        provider = attempt_name,
                        error = %e,
                        "upstream error; cooling down"
                    );
                    entry.set_cooldown(DEFAULT_COOLDOWN_SECS * 1000);
                    continue;
                }
                Err(e) => return Err(e),
            }
        }

        // All providers are cooling down. Return 429 with shortest remaining cooldown.
        let min_remaining = route
            .pool
            .iter()
            .map(|e| e.remaining_cooldown_ms())
            .filter(|&ms| ms > 0)
            .min()
            .unwrap_or(DEFAULT_COOLDOWN_SECS * 1000);

        let retry_after_secs = min_remaining.div_ceil(1000);

        Err(ProxyError::UpstreamRateLimited {
            retry_after_secs,
            message: format!(
                "all {} providers in round-robin pool are rate-limited",
                pool_size
            ),
        })
    }
}

/// Longest delay the router waits before a retry; an upstream asking for
/// longer is answered with its own response instead.
const MAX_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(8);
/// First retry delay; doubles per attempt up to `MAX_RETRY_DELAY`.
const BASE_RETRY_DELAY_MS: u64 = 500;

/// How long to wait before retrying `result`, or `None` if it must not be
/// retried: success, client errors, streams already flowing, the proxy's own
/// quota/cool-down rejections, or an upstream `retry-after` beyond the cap.
fn retry_delay(
    result: &Result<UpstreamResponse, ProxyError>,
    attempt: u32,
) -> Option<std::time::Duration> {
    let backoff = std::time::Duration::from_millis(
        BASE_RETRY_DELAY_MS.saturating_mul(1u64 << attempt.min(16)),
    )
    .min(MAX_RETRY_DELAY);
    match result {
        Err(ProxyError::UpstreamTransport(_)) | Err(ProxyError::UpstreamTimeout { .. }) => {
            Some(backoff)
        }
        Ok(UpstreamResponse::Buffered {
            status: 429 | 500 | 502 | 503 | 504 | 529,
            headers,
            ..
        }) => {
            match headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
            {
                Some(secs) => {
                    let wanted = std::time::Duration::from_secs(secs);
                    (wanted <= MAX_RETRY_DELAY).then(|| wanted.max(backoff))
                }
                None => Some(backoff),
            }
        }
        _ => None,
    }
}

/// Short label for a retried outcome, for logs.
fn describe(result: &Result<UpstreamResponse, ProxyError>) -> String {
    match result {
        Ok(UpstreamResponse::Buffered { status, .. })
        | Ok(UpstreamResponse::Streaming { status, .. }) => format!("status {status}"),
        Err(e) => e.to_string(),
    }
}

/// Extract `retry-after` header value in seconds. Defaults to DEFAULT_COOLDOWN_SECS.
fn extract_retry_after_ms(headers: &HeaderMap) -> u64 {
    headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(DEFAULT_COOLDOWN_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::providers::AuthHeader;
    use crate::adapters::providers::upstream::{Quirks, UpstreamProvider};

    fn named_provider(name: &str) -> Arc<dyn Provider> {
        Arc::new(UpstreamProvider::new(
            name.to_string(),
            Some("https://example.invalid".to_string()),
            None,
            AuthHeader::Passthrough,
            Quirks::none(),
            reqwest::Client::new(),
        ))
    }

    fn dummy() -> Arc<dyn Provider> {
        named_provider("anthropic")
    }

    #[test]
    fn select_matches_glob_prefix() {
        let p = RoutingProvider::builder()
            .rule("glm-*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .build();
        assert_eq!(p.select("glm-4.6").unwrap().matcher.glob().glob(), "glm-*");
        assert_eq!(
            p.select("claude-3-5-sonnet").unwrap().matcher.glob().glob(),
            "*"
        );
    }

    #[test]
    fn select_first_match_wins() {
        let p = RoutingProvider::builder()
            .rule("claude-*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .build();
        assert_eq!(
            p.select("claude-3-5-sonnet").unwrap().matcher.glob().glob(),
            "claude-*"
        );
    }

    #[test]
    fn select_returns_none_when_no_rule_matches() {
        let p = RoutingProvider::builder()
            .rule("glm-*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .build();
        assert!(p.select("claude-x").is_none());
    }

    #[test]
    fn name_is_router() {
        let p = RoutingProvider::builder().build();
        assert_eq!(p.name(), "router");
    }

    #[test]
    fn parse_model_delegates_to_protocol() {
        let p = RoutingProvider::builder().build();
        let body = br#"{"model":"glm-4.6","messages":[]}"#;
        assert_eq!(p.parse_model(body).unwrap(), "glm-4.6");
    }

    #[test]
    fn rule_rejects_invalid_glob() {
        let res =
            RoutingProvider::builder().rule("[invalid", RoutingStrategy::Failover, dummy(), vec![]);
        assert!(res.is_err());
    }

    #[test]
    fn round_robin_pool_has_all_providers() {
        let p = RoutingProvider::builder()
            .rule(
                "*",
                RoutingStrategy::RoundRobin,
                dummy(),
                vec![dummy(), dummy()],
            )
            .unwrap()
            .build();
        let route = p.select("anything").unwrap();
        assert_eq!(route.pool.len(), 3);
        assert!(matches!(route.strategy, RoutingStrategy::RoundRobin));
    }

    #[test]
    fn pool_entry_defaults_to_default_concurrency() {
        let p = RoutingProvider::builder()
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .build();
        let route = p.select("anything").unwrap();
        assert_eq!(
            route.pool[0].semaphore.available_permits(),
            DEFAULT_MAX_CONCURRENT
        );
    }

    #[test]
    fn builder_applies_per_provider_concurrency() {
        let mut map = std::collections::HashMap::new();
        // dummy() is an UpstreamProvider whose name() is "anthropic".
        map.insert("anthropic".to_string(), 3usize);
        let p = RoutingProvider::builder()
            .concurrency(map)
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .build();
        let route = p.select("anything").unwrap();
        assert_eq!(route.pool[0].semaphore.available_permits(), 3);
    }

    #[test]
    fn rules_and_aliases_share_one_semaphore_per_provider() {
        let mut map = std::collections::HashMap::new();
        map.insert("anthropic".to_string(), 2usize);
        let p = RoutingProvider::builder()
            .concurrency(map)
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .alias(
                "smart",
                RoutingStrategy::Failover,
                vec![("anthropic".into(), dummy(), "m".into())],
            )
            .build();
        let rule_sem = &p.select("x").unwrap().pool[0].semaphore;
        let alias_entry = &p.aliases["smart"].pool[0];
        assert!(Arc::ptr_eq(rule_sem, &alias_entry.semaphore));
        assert_eq!(alias_entry.semaphore.available_permits(), 2);
        assert_eq!(alias_entry.affinity_id, "anthropic/m");
    }

    #[test]
    fn pool_entry_cooldown_lifecycle() {
        let entry =
            PoolEntry::with_concurrency(dummy(), "test-a".to_string(), DEFAULT_MAX_CONCURRENT);
        assert!(!entry.is_cooling_down());

        // Set cooldown for 5 seconds.
        entry.set_cooldown(5000);
        assert!(entry.is_cooling_down());
        assert!(entry.remaining_cooldown_ms() > 0);

        // Set cooldown in the past — should auto-expire.
        entry.cooldown_until.store(1, Ordering::Relaxed);
        assert!(!entry.is_cooling_down());
        assert_eq!(entry.remaining_cooldown_ms(), 0);
    }

    #[test]
    fn split_namespace_returns_some_for_slash_separated() {
        assert_eq!(split_namespace("zai/glm-5"), Some(("zai", "glm-5")));
    }

    #[test]
    fn split_namespace_returns_none_for_no_slash() {
        assert_eq!(split_namespace("glm-5"), None);
    }

    #[test]
    fn split_namespace_splits_on_first_slash_only() {
        assert_eq!(
            split_namespace("zai/glm-5/extra"),
            Some(("zai", "glm-5/extra"))
        );
    }

    #[test]
    fn split_namespace_empty_after_slash() {
        assert_eq!(split_namespace("zai/"), Some(("zai", "")));
    }

    #[test]
    fn rewrite_model_in_body_replaces_model_field() {
        let body = br#"{"model":"zai/glm-5","messages":[{"role":"user","content":"hi"}]}"#;
        let result = rewrite_model_in_body(body, "glm-5").unwrap();
        let v: serde_json::Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(v["model"].as_str().unwrap(), "glm-5");
    }

    #[test]
    fn rewrite_model_in_body_preserves_other_fields() {
        let body = br#"{"model":"zai/glm-5","max_tokens":50,"stream":true}"#;
        let result = rewrite_model_in_body(body, "glm-5").unwrap();
        let v: serde_json::Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(v["model"].as_str().unwrap(), "glm-5");
        assert_eq!(v["max_tokens"].as_u64().unwrap(), 50);
        assert!(v["stream"].as_bool().unwrap());
    }

    #[test]
    fn resolve_provider_finds_named_provider() {
        let zai = named_provider("zai");
        let anthropic = named_provider("anthropic");

        let mut leaves = std::collections::HashMap::new();
        leaves.insert("zai".to_string(), zai);
        leaves.insert("anthropic".to_string(), anthropic);

        let router = RoutingProvider::builder()
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .leaves(leaves)
            .build();

        let resolved = router.resolve_provider("zai/glm-5");
        assert!(resolved.is_some(), "namespace should resolve provider");
        let (namespace, provider, bare_model) = resolved.unwrap();
        assert_eq!(namespace, "zai");
        assert_eq!(provider.name(), "zai");
        assert_eq!(bare_model, "glm-5");
    }

    #[test]
    fn resolve_provider_returns_none_for_no_namespace() {
        let router = RoutingProvider::builder().build();
        assert!(router.resolve_provider("glm-5").is_none());
    }

    #[test]
    fn resolve_provider_returns_none_for_unknown_namespace() {
        let mut leaves = std::collections::HashMap::new();
        leaves.insert("zai".to_string(), dummy());

        let router = RoutingProvider::builder().leaves(leaves).build();

        assert!(router.resolve_provider("nonexistent/glm-5").is_none());
    }

    #[tokio::test]
    async fn forward_with_unknown_namespace_returns_400() {
        let router = RoutingProvider::builder()
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .build();

        let body = Bytes::from_static(br#"{"model":"nonexistent/glm-5","messages":[]}"#);
        let result = router
            .forward("/v1/messages", &HeaderMap::new(), body, false)
            .await;
        match result {
            Err(ProxyError::BadRequest(msg)) => {
                assert!(
                    msg.contains("nonexistent"),
                    "error should mention the namespace, got: {msg}"
                );
            }
            _other => panic!("expected BadRequest, got success response"),
        }
    }

    /// Leaf that records which forward method the router entered, and can
    /// declare one model as Anthropic-only — the OpenCode Go shape.
    struct RecordingProvider {
        formats: FormatSupport,
        anthropic_only_model: Option<String>,
        openai_only_model: Option<String>,
        calls: Arc<std::sync::Mutex<Vec<&'static str>>>,
    }

    impl RecordingProvider {
        fn with_anthropic_only_model(mut self, model: &str) -> Self {
            self.anthropic_only_model = Some(model.to_string());
            self
        }

        /// The `responses` shape: routing sees OpenAI-only.
        fn with_openai_only_model(mut self, model: &str) -> Self {
            self.openai_only_model = Some(model.to_string());
            self
        }

        fn calls(&self) -> Arc<std::sync::Mutex<Vec<&'static str>>> {
            Arc::clone(&self.calls)
        }
    }

    #[async_trait]
    impl Provider for RecordingProvider {
        fn name(&self) -> &str {
            "recorder"
        }
        fn supported_formats(&self) -> FormatSupport {
            self.formats
        }
        fn supported_formats_for(&self, model: &str) -> FormatSupport {
            if self.anthropic_only_model.as_deref() == Some(model) {
                return FormatSupport {
                    anthropic: true,
                    openai: false,
                };
            }
            if self.openai_only_model.as_deref() == Some(model) {
                return FormatSupport {
                    anthropic: false,
                    openai: true,
                };
            }
            self.supported_formats()
        }
        fn parse_model(&self, body: &[u8]) -> Result<String, String> {
            messages_protocol::parse_model(body)
        }
        fn usage_parser(&self) -> Box<dyn UsageParser> {
            messages_protocol::usage_parser()
        }
        fn parse_usage_json(&self, body: &[u8]) -> Result<UsageRecord, String> {
            messages_protocol::parse_usage_json(body)
        }
        async fn forward(
            &self,
            _path: &str,
            _headers: &HeaderMap,
            _body: Bytes,
            _streaming: bool,
        ) -> Result<UpstreamResponse, ProxyError> {
            self.calls.lock().unwrap().push("forward");
            Ok(UpstreamResponse::Buffered {
                status: 200,
                headers: HeaderMap::new(),
                body: Bytes::from_static(
                    br#"{"id":"msg_1","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
                ),
                provider_id: "recorder".to_string(),
                translation_direction: None,
            })
        }
        async fn forward_openai(
            &self,
            _path: &str,
            _headers: &HeaderMap,
            _body: Bytes,
            _streaming: bool,
        ) -> Result<UpstreamResponse, ProxyError> {
            self.calls.lock().unwrap().push("forward_openai");
            Ok(UpstreamResponse::Buffered {
                status: 200,
                headers: HeaderMap::new(),
                body: Bytes::from_static(
                    br#"{"id":"c1","object":"chat.completion","model":"m","choices":[{"index":0,"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#,
                ),
                provider_id: "recorder".to_string(),
                translation_direction: None,
            })
        }
    }

    fn fake_provider_supporting_both() -> RecordingProvider {
        RecordingProvider {
            formats: FormatSupport::both(),
            anthropic_only_model: None,
            openai_only_model: None,
            calls: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    fn router_with_single_rule(pattern: &str, leaf: RecordingProvider) -> RoutingProvider {
        RoutingProvider::builder()
            .rule(pattern, RoutingStrategy::Failover, Arc::new(leaf), vec![])
            .unwrap()
            .build()
    }

    /// Register the leaf under a namespace so `provider/model` resolves to it.
    fn router_with_namespaced_leaf(namespace: &str, leaf: RecordingProvider) -> RoutingProvider {
        let mut leaves: std::collections::HashMap<String, Arc<dyn Provider>> =
            std::collections::HashMap::new();
        leaves.insert(namespace.to_string(), Arc::new(leaf));
        RoutingProvider::builder()
            .rule("*", RoutingStrategy::Failover, dummy(), vec![])
            .unwrap()
            .leaves(leaves)
            .build()
    }

    #[tokio::test]
    async fn openai_client_asking_for_an_anthropic_only_model_is_translated() {
        // The provider serves both formats in general, but qwen3.7-max only on
        // its Anthropic endpoint — the OpenCode Go shape.
        let leaf = fake_provider_supporting_both().with_anthropic_only_model("qwen3.7-max");
        let calls = leaf.calls();
        let router = router_with_single_rule("*", leaf);

        let body = Bytes::from(r#"{"model":"qwen3.7-max","messages":[]}"#);
        router
            .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
            .await
            .unwrap();

        // Translated: the leaf was entered through the Anthropic method.
        assert_eq!(calls.lock().unwrap().as_slice(), &["forward"]);
    }

    #[tokio::test]
    async fn openai_client_asking_for_an_unruled_model_still_passes_through() {
        let leaf = fake_provider_supporting_both();
        let calls = leaf.calls();
        let router = router_with_single_rule("*", leaf);

        let body = Bytes::from(r#"{"model":"kimi-k3","messages":[]}"#);
        router
            .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
            .await
            .unwrap();

        assert_eq!(calls.lock().unwrap().as_slice(), &["forward_openai"]);
    }

    /// Namespace path, OpenAI client. The rule must be looked up with the
    /// **bare** model — `go/qwen3.7-max` matches nothing, so passing the
    /// namespaced string would leave the request untranslated.
    #[tokio::test]
    async fn namespaced_openai_client_looks_the_rule_up_by_bare_model() {
        let leaf = fake_provider_supporting_both().with_anthropic_only_model("qwen3.7-max");
        let calls = leaf.calls();
        let router = router_with_namespaced_leaf("go", leaf);

        let body = Bytes::from(r#"{"model":"go/qwen3.7-max","messages":[]}"#);
        router
            .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
            .await
            .unwrap();

        assert_eq!(calls.lock().unwrap().as_slice(), &["forward"]);
    }

    /// Namespace path, Anthropic client — the mirror of the test above, with
    /// an OpenAI-only (i.e. `responses`) model so a namespaced lookup would
    /// fall back to "both" and pass through to `forward` instead.
    #[tokio::test]
    async fn namespaced_anthropic_client_looks_the_rule_up_by_bare_model() {
        let leaf = fake_provider_supporting_both().with_openai_only_model("grok-4.5");
        let calls = leaf.calls();
        let router = router_with_namespaced_leaf("go", leaf);

        let body = Bytes::from(r#"{"model":"go/grok-4.5","messages":[]}"#);
        router
            .forward("/v1/messages", &HeaderMap::new(), body, false)
            .await
            .unwrap();

        assert_eq!(calls.lock().unwrap().as_slice(), &["forward_openai"]);
    }

    fn header<'a>(resp: &'a UpstreamResponse, name: &str) -> Option<&'a str> {
        let h = match resp {
            UpstreamResponse::Buffered { headers, .. } => headers,
            UpstreamResponse::Streaming { headers, .. } => headers,
        };
        h.get(name).and_then(|v| v.to_str().ok())
    }

    fn provider_id(resp: &UpstreamResponse) -> &str {
        match resp {
            UpstreamResponse::Buffered { provider_id, .. } => provider_id,
            UpstreamResponse::Streaming { provider_id, .. } => provider_id,
        }
    }

    #[tokio::test]
    async fn glob_route_sets_attribution_headers() {
        let router = router_with_single_rule("*", fake_provider_supporting_both());
        let body = Bytes::from(r#"{"model":"kimi-k3","messages":[]}"#);
        let resp = router
            .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
            .await
            .unwrap();
        assert_eq!(header(&resp, PROVIDER_HEADER), Some("recorder"));
        assert_eq!(header(&resp, MODEL_HEADER), Some("kimi-k3"));
        assert_eq!(provider_id(&resp), "recorder");
    }

    #[tokio::test]
    async fn namespace_route_sets_attribution_headers() {
        let router = router_with_namespaced_leaf("go", fake_provider_supporting_both());
        let body = Bytes::from(r#"{"model":"go/qwen3.7-max","messages":[]}"#);
        let resp = router
            .forward("/v1/messages", &HeaderMap::new(), body, false)
            .await
            .unwrap();
        // The namespace is the provider's config name, not the leaf's `name()`.
        assert_eq!(header(&resp, PROVIDER_HEADER), Some("go"));
        assert_eq!(header(&resp, MODEL_HEADER), Some("qwen3.7-max"));
        assert_eq!(provider_id(&resp), "go");
    }

    #[tokio::test]
    async fn named_rule_attributes_to_the_config_name() {
        let leaf: Arc<dyn Provider> = Arc::new(fake_provider_supporting_both());
        let router = RoutingProvider::builder()
            .rule_named(
                "*",
                RoutingStrategy::Failover,
                vec![("my-codex".to_string(), leaf)],
            )
            .unwrap()
            .build();
        let body = Bytes::from(r#"{"model":"gpt-5","messages":[]}"#);
        let resp = router
            .forward_openai("/chat/completions", &HeaderMap::new(), body, false)
            .await
            .unwrap();
        assert_eq!(header(&resp, PROVIDER_HEADER), Some("my-codex"));
        assert_eq!(provider_id(&resp), "my-codex");
    }

    fn forced(format: Option<WireFormat>) -> TargetSettings {
        TargetSettings {
            format,
            ..TargetSettings::default()
        }
    }

    #[test]
    fn narrow_forces_the_wire_format_the_leaf_offers() {
        let both = FormatSupport::both();
        let anthropic = forced(Some(WireFormat::Anthropic)).narrow(both);
        assert!(anthropic.anthropic && !anthropic.openai);
        for f in [WireFormat::OpenAi, WireFormat::Responses] {
            let openai = forced(Some(f)).narrow(both);
            assert!(!openai.anthropic && openai.openai, "{f:?}");
        }
        let unforced = forced(None).narrow(both);
        assert!(unforced.anthropic && unforced.openai);
    }

    #[test]
    fn narrow_ignores_a_format_the_leaf_has_no_endpoint_for() {
        let openai_only = FormatSupport {
            anthropic: false,
            openai: true,
        };
        let s = forced(Some(WireFormat::Anthropic)).narrow(openai_only);
        assert!(!s.anthropic && s.openai);
    }

    #[test]
    fn namespace_inherits_the_first_matching_entry_for_its_credential() {
        let mut anthropic = TargetSettings::default();
        anthropic.format = Some(WireFormat::Anthropic);
        let mut responses = TargetSettings::default();
        responses.format = Some(WireFormat::Responses);
        let router = RoutingProvider::builder()
            .inherit_for_namespace("og", "minimax-*", anthropic)
            .unwrap()
            .inherit_for_namespace("og", "minimax-*", responses)
            .unwrap()
            .inherit_for_namespace("other", "glm-5", TargetSettings::default())
            .unwrap()
            .build();
        assert_eq!(
            router.inherited_settings("og", "minimax-m2").format,
            Some(WireFormat::Anthropic)
        );
        assert_eq!(router.inherited_settings("og", "glm-5").format, None);
        assert_eq!(router.inherited_settings("nope", "minimax-m2").format, None);
    }

    #[test]
    fn select_direction_passthrough_when_client_format_supported() {
        // dual provider — every client format is a passthrough
        let (dir, up) =
            RoutingProvider::select_direction(ApiFormat::Anthropic, FormatSupport::both());
        assert_eq!(dir, Direction::Passthrough);
        assert_eq!(up, ApiFormat::Anthropic);

        let (dir, up) = RoutingProvider::select_direction(ApiFormat::OpenAI, FormatSupport::both());
        assert_eq!(dir, Direction::Passthrough);
        assert_eq!(up, ApiFormat::OpenAI);
    }

    #[test]
    fn select_direction_translates_when_client_format_unsupported() {
        // provider only speaks OpenAI; an Anthropic client must be translated
        let (dir, up) = RoutingProvider::select_direction(
            ApiFormat::Anthropic,
            FormatSupport::single(ApiFormat::OpenAI),
        );
        assert_eq!(dir, Direction::AnthropicToOpenAI);
        assert_eq!(up, ApiFormat::OpenAI);

        // provider only speaks Anthropic; an OpenAI client must be translated
        let (dir, up) = RoutingProvider::select_direction(
            ApiFormat::OpenAI,
            FormatSupport::single(ApiFormat::Anthropic),
        );
        assert_eq!(dir, Direction::OpenAIToAnthropic);
        assert_eq!(up, ApiFormat::Anthropic);
    }
}
