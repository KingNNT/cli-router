//! OpenAI Responses API (client side) ⇄ Chat Completions (proxy side).
//!
//! `POST /v1/responses` is served by translating the request to Chat
//! Completions, running it through the normal OpenAI path (routing,
//! cross-format translation, usage logging), and translating the result
//! back — buffered here, streaming in [`wrap_chat_stream_as_responses`].

use crate::application::errors::ProxyError;
use serde_json::{Map, Value, json};

fn invalid(field: &'static str, reason: impl Into<String>) -> ProxyError {
    ProxyError::TranslationInvalidRequest {
        field,
        reason: reason.into(),
    }
}

/// Translate a Responses API request body into a Chat Completions body.
pub fn translate_request(body: &[u8]) -> Result<Vec<u8>, ProxyError> {
    let req: Value =
        serde_json::from_slice(body).map_err(|e| invalid("body", format!("invalid JSON: {e}")))?;
    let req = req
        .as_object()
        .ok_or_else(|| invalid("body", "expected a JSON object"))?;
    if req
        .get("previous_response_id")
        .is_some_and(|v| !v.is_null())
    {
        return Err(invalid(
            "previous_response_id",
            "stored responses are not supported; send the full conversation in `input`",
        ));
    }
    let model = req
        .get("model")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("model", "required"))?;

    let mut messages = Vec::new();
    if let Some(instructions) = req.get("instructions").and_then(Value::as_str) {
        messages.push(json!({"role": "system", "content": instructions}));
    }
    match req.get("input") {
        Some(Value::String(text)) => messages.push(json!({"role": "user", "content": text})),
        Some(Value::Array(items)) => push_items(items, &mut messages)?,
        _ => return Err(invalid("input", "required: a string or an array of items")),
    }

    let mut out = Map::new();
    out.insert("model".into(), json!(model));
    out.insert("messages".into(), Value::Array(messages));
    if let Some(tools) = req.get("tools").and_then(Value::as_array) {
        let tools = tools
            .iter()
            .map(translate_tool)
            .collect::<Result<Vec<_>, _>>()?;
        out.insert("tools".into(), Value::Array(tools));
    }
    if let Some(choice) = req.get("tool_choice") {
        out.insert("tool_choice".into(), translate_tool_choice(choice));
    }
    if let Some(max) = req.get("max_output_tokens").filter(|v| !v.is_null()) {
        out.insert("max_tokens".into(), max.clone());
    }
    for key in [
        "temperature",
        "top_p",
        "parallel_tool_calls",
        "stream",
        "user",
    ] {
        if let Some(v) = req.get(key).filter(|v| !v.is_null()) {
            out.insert(key.into(), v.clone());
        }
    }
    if let Some(effort) = req
        .get("reasoning")
        .and_then(|r| r.get("effort"))
        .filter(|v| !v.is_null())
    {
        out.insert("reasoning_effort".into(), effort.clone());
    }
    if let Some(format) = req.get("text").and_then(|t| t.get("format"))
        && let Some(rf) = translate_format(format)
    {
        out.insert("response_format".into(), rf);
    }
    serde_json::to_vec(&Value::Object(out)).map_err(|e| invalid("body", e.to_string()))
}

/// Append chat messages for Responses `input` items. Consecutive assistant
/// text and `function_call` items fold into one assistant message.
fn push_items(items: &[Value], messages: &mut Vec<Value>) -> Result<(), ProxyError> {
    for item in items {
        let kind = item
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("message");
        match kind {
            "message" => {
                let role = match item.get("role").and_then(Value::as_str) {
                    Some("developer") | Some("system") => "system",
                    Some("assistant") => "assistant",
                    Some("user") | None => "user",
                    Some(other) => return Err(invalid("input", format!("unknown role '{other}'"))),
                };
                let content = translate_content(item.get("content"), role == "assistant")?;
                messages.push(json!({"role": role, "content": content}));
            }
            "function_call" => {
                let call = json!({
                    "id": item.get("call_id").cloned().unwrap_or(Value::Null),
                    "type": "function",
                    "function": {
                        "name": item.get("name").cloned().unwrap_or(Value::Null),
                        "arguments": item.get("arguments").cloned().unwrap_or(json!("{}")),
                    }
                });
                let reuse = messages.last_mut().filter(|m| {
                    m["role"] == "assistant"
                        && (m.get("tool_calls").is_some() || m["content"].is_string())
                });
                match reuse {
                    Some(last) => {
                        let calls = last
                            .as_object_mut()
                            .expect("messages are objects")
                            .entry("tool_calls")
                            .or_insert_with(|| json!([]));
                        calls
                            .as_array_mut()
                            .expect("tool_calls is an array")
                            .push(call);
                    }
                    None => messages
                        .push(json!({"role": "assistant", "content": null, "tool_calls": [call]})),
                }
            }
            "function_call_output" => {
                let output = match item.get("output") {
                    Some(Value::String(s)) => json!(s),
                    Some(other) => json!(other.to_string()),
                    None => json!(""),
                };
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": item.get("call_id").cloned().unwrap_or(Value::Null),
                    "content": output,
                }));
            }
            // Reasoning items carry provider-private state; chat upstreams
            // cannot use them.
            "reasoning" => {}
            other => return Err(invalid("input", format!("unsupported item type '{other}'"))),
        }
    }
    Ok(())
}

/// Responses content (string or parts) → chat content. Assistant text parts
/// collapse to a plain string.
fn translate_content(content: Option<&Value>, assistant: bool) -> Result<Value, ProxyError> {
    let parts = match content {
        None | Some(Value::Null) => return Ok(json!("")),
        Some(Value::String(s)) => return Ok(json!(s)),
        Some(Value::Array(parts)) => parts,
        Some(_) => {
            return Err(invalid(
                "input",
                "message content must be a string or array",
            ));
        }
    };
    if assistant {
        let text: String = parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect();
        return Ok(json!(text));
    }
    let parts = parts
        .iter()
        .map(|p| match p.get("type").and_then(Value::as_str) {
            Some("input_text") | Some("output_text") | Some("text") => {
                Ok(json!({"type": "text", "text": p.get("text").cloned().unwrap_or(json!(""))}))
            }
            Some("input_image") => {
                let mut image = Map::new();
                let url = p
                    .get("image_url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("input", "input_image needs image_url"))?;
                image.insert("url".into(), json!(url));
                if let Some(detail) = p.get("detail") {
                    image.insert("detail".into(), detail.clone());
                }
                Ok(json!({"type": "image_url", "image_url": image}))
            }
            Some(other) => Err(invalid(
                "input",
                format!("unsupported content part '{other}'"),
            )),
            None => Err(invalid("input", "content part without a type")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Value::Array(parts))
}

fn translate_tool(tool: &Value) -> Result<Value, ProxyError> {
    match tool.get("type").and_then(Value::as_str) {
        Some("function") => {
            let mut function = Map::new();
            for key in ["name", "description", "parameters", "strict"] {
                if let Some(v) = tool.get(key).filter(|v| !v.is_null()) {
                    function.insert(key.into(), v.clone());
                }
            }
            Ok(json!({"type": "function", "function": function}))
        }
        other => Err(invalid(
            "tools",
            format!("unsupported tool type '{}'", other.unwrap_or("none")),
        )),
    }
}

fn translate_tool_choice(choice: &Value) -> Value {
    match choice {
        Value::Object(o) if o.get("type").and_then(Value::as_str) == Some("function") => {
            json!({"type": "function", "function": {"name": o.get("name").cloned().unwrap_or(Value::Null)}})
        }
        other => other.clone(),
    }
}

fn translate_format(format: &Value) -> Option<Value> {
    match format.get("type").and_then(Value::as_str)? {
        "json_object" => Some(json!({"type": "json_object"})),
        "json_schema" => {
            let mut schema = format.as_object()?.clone();
            schema.remove("type");
            Some(json!({"type": "json_schema", "json_schema": schema}))
        }
        _ => None,
    }
}

/// A fresh id with the given prefix (`resp_`, `msg_`, `fc_`).
pub(crate) fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

/// Chat `usage` → Responses `usage` (`null` when absent).
pub(crate) fn translate_usage(usage: Option<&Value>) -> Value {
    let Some(u) = usage.filter(|u| u.is_object()) else {
        return Value::Null;
    };
    let n = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
    let input = n(u.get("prompt_tokens"));
    let output = n(u.get("completion_tokens"));
    json!({
        "input_tokens": input,
        "output_tokens": output,
        "total_tokens": u.get("total_tokens").and_then(Value::as_u64).unwrap_or(input + output),
        "input_tokens_details": {
            "cached_tokens": n(u.pointer("/prompt_tokens_details/cached_tokens")),
        },
        "output_tokens_details": {
            "reasoning_tokens": n(u.pointer("/completion_tokens_details/reasoning_tokens")),
        },
    })
}

/// `(status, incomplete_details)` for a chat `finish_reason`.
pub(crate) fn completion_status(finish_reason: Option<&str>) -> (&'static str, Value) {
    match finish_reason {
        Some("length") => ("incomplete", json!({"reason": "max_output_tokens"})),
        Some("content_filter") => ("incomplete", json!({"reason": "content_filter"})),
        _ => ("completed", Value::Null),
    }
}

/// Assemble a Responses object around `output` items.
pub(crate) fn response_object(
    id: &str,
    created_at: u64,
    model: &str,
    status: &str,
    incomplete_details: Value,
    output: Vec<Value>,
    usage: Value,
) -> Value {
    let output_text: String = output
        .iter()
        .filter(|i| i["type"] == "message")
        .flat_map(|i| i["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|c| c["text"].as_str().map(str::to_string))
        .collect();
    json!({
        "id": id,
        "object": "response",
        "created_at": created_at,
        "status": status,
        "model": model,
        "output": output,
        "output_text": output_text,
        "incomplete_details": incomplete_details,
        "error": null,
        "usage": usage,
    })
}

/// Translate a buffered Chat Completions response into a Responses object.
pub fn translate_response(chat: &[u8], requested_model: &str) -> Result<Vec<u8>, ProxyError> {
    let chat: Value = serde_json::from_slice(chat)
        .map_err(|e| invalid("response", format!("invalid JSON: {e}")))?;
    let choice = &chat["choices"][0];
    let finish = choice["finish_reason"].as_str();
    let (status, incomplete) = completion_status(finish);
    let message = &choice["message"];

    let mut output = Vec::new();
    if let Some(text) = message["content"].as_str().filter(|t| !t.is_empty()) {
        output.push(json!({
            "type": "message",
            "id": new_id("msg_"),
            "role": "assistant",
            "status": status,
            "content": [{"type": "output_text", "text": text, "annotations": []}],
        }));
    }
    for call in message["tool_calls"].as_array().into_iter().flatten() {
        output.push(json!({
            "type": "function_call",
            "id": new_id("fc_"),
            "call_id": call["id"],
            "name": call["function"]["name"],
            "arguments": call["function"]["arguments"].as_str().unwrap_or("{}"),
            "status": "completed",
        }));
    }
    let created = chat["created"].as_u64().unwrap_or(0);
    let body = response_object(
        &new_id("resp_"),
        created,
        requested_model,
        status,
        incomplete,
        output,
        translate_usage(chat.get("usage")),
    );
    serde_json::to_vec(&body).map_err(|e| invalid("response", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(v: Value) -> Value {
        let out = translate_request(&serde_json::to_vec(&v).unwrap()).unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    fn req_err(v: Value) -> String {
        translate_request(&serde_json::to_vec(&v).unwrap())
            .unwrap_err()
            .to_string()
    }

    fn resp(chat: Value) -> Value {
        let out = translate_response(&serde_json::to_vec(&chat).unwrap(), "smart").unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    #[test]
    fn string_input_becomes_a_user_message() {
        let out = req(json!({"model": "smart", "input": "hi"}));
        assert_eq!(out["model"], "smart");
        assert_eq!(out["messages"], json!([{"role": "user", "content": "hi"}]));
        assert!(out.get("stream").is_none());
    }

    #[test]
    fn instructions_become_the_system_message() {
        let out = req(json!({"model": "m", "instructions": "be brief", "input": "hi"}));
        assert_eq!(
            out["messages"],
            json!([
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "hi"}
            ])
        );
    }

    #[test]
    fn message_items_map_content_parts() {
        let out = req(json!({"model": "m", "input": [
            {"type": "message", "role": "developer", "content": "rules"},
            {"role": "user", "content": [
                {"type": "input_text", "text": "look"},
                {"type": "input_image", "image_url": "https://x/img.png", "detail": "low"}
            ]},
            {"type": "message", "role": "assistant", "content": [
                {"type": "output_text", "text": "seen"}
            ]}
        ]}));
        assert_eq!(
            out["messages"],
            json!([
                {"role": "system", "content": "rules"},
                {"role": "user", "content": [
                    {"type": "text", "text": "look"},
                    {"type": "image_url", "image_url": {"url": "https://x/img.png", "detail": "low"}}
                ]},
                {"role": "assistant", "content": "seen"}
            ])
        );
    }

    #[test]
    fn function_calls_fold_into_one_assistant_message() {
        let out = req(json!({"model": "m", "input": [
            {"role": "user", "content": "weather?"},
            {"type": "reasoning", "id": "rs_1", "summary": []},
            {"type": "function_call", "call_id": "c1", "name": "get", "arguments": "{\"a\":1}"},
            {"type": "function_call", "call_id": "c2", "name": "get", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "sunny"},
            {"type": "function_call_output", "call_id": "c2", "output": "rain"}
        ]}));
        assert_eq!(
            out["messages"],
            json!([
                {"role": "user", "content": "weather?"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "get", "arguments": "{\"a\":1}"}},
                    {"id": "c2", "type": "function", "function": {"name": "get", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": "c1", "content": "sunny"},
                {"role": "tool", "tool_call_id": "c2", "content": "rain"}
            ])
        );
    }

    #[test]
    fn assistant_text_then_function_call_share_a_message() {
        let out = req(json!({"model": "m", "input": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "let me check"}]},
            {"type": "function_call", "call_id": "c1", "name": "get", "arguments": "{}"}
        ]}));
        assert_eq!(
            out["messages"],
            json!([{"role": "assistant", "content": "let me check", "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "get", "arguments": "{}"}}
            ]}])
        );
    }

    #[test]
    fn tools_options_and_format_are_mapped() {
        let out = req(json!({
            "model": "m", "input": "hi", "stream": true,
            "tools": [{"type": "function", "name": "get", "description": "d",
                       "parameters": {"type": "object"}, "strict": true}],
            "tool_choice": {"type": "function", "name": "get"},
            "parallel_tool_calls": false,
            "max_output_tokens": 50, "temperature": 0.2, "top_p": 0.9,
            "reasoning": {"effort": "high"},
            "text": {"format": {"type": "json_schema", "name": "out",
                                 "schema": {"type": "object"}, "strict": true}},
            "store": false, "metadata": {"k": "v"}, "user": "u1"
        }));
        assert_eq!(
            out["tools"],
            json!([{"type": "function", "function": {"name": "get", "description": "d",
                     "parameters": {"type": "object"}, "strict": true}}])
        );
        assert_eq!(
            out["tool_choice"],
            json!({"type": "function", "function": {"name": "get"}})
        );
        assert_eq!(out["parallel_tool_calls"], false);
        assert_eq!(out["max_tokens"], 50);
        assert_eq!(out["temperature"], 0.2);
        assert_eq!(out["top_p"], 0.9);
        assert_eq!(out["reasoning_effort"], "high");
        assert_eq!(
            out["response_format"],
            json!({"type": "json_schema", "json_schema": {"name": "out",
                    "schema": {"type": "object"}, "strict": true}})
        );
        assert_eq!(out["stream"], true);
        assert_eq!(out["user"], "u1");
        assert!(out.get("store").is_none() && out.get("metadata").is_none());
    }

    #[test]
    fn string_tool_choice_and_json_object_format_pass_through() {
        let out = req(
            json!({"model": "m", "input": "hi", "tool_choice": "required",
                             "text": {"format": {"type": "json_object"}}}),
        );
        assert_eq!(out["tool_choice"], "required");
        assert_eq!(out["response_format"], json!({"type": "json_object"}));
        let out = req(json!({"model": "m", "input": "hi", "text": {"format": {"type": "text"}}}));
        assert!(out.get("response_format").is_none());
    }

    #[test]
    fn unsupported_requests_are_rejected() {
        assert!(
            req_err(json!({"model": "m", "input": "hi", "previous_response_id": "resp_1"}))
                .contains("previous_response_id")
        );
        assert!(
            req_err(json!({"model": "m", "input": "hi", "tools": [{"type": "web_search"}]}))
                .contains("web_search")
        );
        assert!(
            req_err(json!({"model": "m", "input": [{"type": "file_search_call"}]}))
                .contains("file_search_call")
        );
        assert!(req_err(json!({"input": "hi"})).contains("model"));
        assert!(req_err(json!({"model": "m"})).contains("input"));
    }

    #[test]
    fn null_previous_response_id_is_accepted() {
        let out = req(json!({"model": "m", "input": "hi", "previous_response_id": null}));
        assert_eq!(out["messages"][0]["content"], "hi");
    }

    #[test]
    fn text_response_becomes_a_message_item() {
        let out = resp(json!({
            "id": "chatcmpl-1", "object": "chat.completion", "created": 1700000000,
            "model": "glm-5",
            "choices": [{"index": 0, "finish_reason": "stop",
                         "message": {"role": "assistant", "content": "hello"}}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 3, "total_tokens": 13,
                      "prompt_tokens_details": {"cached_tokens": 4},
                      "completion_tokens_details": {"reasoning_tokens": 1}}
        }));
        assert_eq!(out["object"], "response");
        assert!(out["id"].as_str().unwrap().starts_with("resp_"));
        assert_eq!(out["status"], "completed");
        assert_eq!(out["model"], "smart");
        assert_eq!(out["created_at"], 1700000000);
        assert_eq!(out["incomplete_details"], Value::Null);
        assert_eq!(out["output"].as_array().unwrap().len(), 1);
        let msg = &out["output"][0];
        assert_eq!(msg["type"], "message");
        assert_eq!(msg["role"], "assistant");
        assert_eq!(msg["status"], "completed");
        assert_eq!(
            msg["content"],
            json!([{"type": "output_text", "text": "hello", "annotations": []}])
        );
        assert_eq!(out["output_text"], "hello");
        assert_eq!(
            out["usage"],
            json!({"input_tokens": 10, "output_tokens": 3, "total_tokens": 13,
                   "input_tokens_details": {"cached_tokens": 4},
                   "output_tokens_details": {"reasoning_tokens": 1}})
        );
    }

    #[test]
    fn tool_calls_become_function_call_items() {
        let out = resp(json!({
            "id": "c", "model": "m", "created": 1,
            "choices": [{"index": 0, "finish_reason": "tool_calls",
                "message": {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "call_1", "type": "function",
                     "function": {"name": "get", "arguments": "{\"a\":1}"}}
                ]}}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }));
        assert_eq!(out["status"], "completed");
        let items = out["output"].as_array().unwrap();
        assert_eq!(items.len(), 1, "no empty message item");
        assert_eq!(items[0]["type"], "function_call");
        assert_eq!(items[0]["call_id"], "call_1");
        assert_eq!(items[0]["name"], "get");
        assert_eq!(items[0]["arguments"], "{\"a\":1}");
        assert_eq!(items[0]["status"], "completed");
        assert!(items[0]["id"].as_str().unwrap().starts_with("fc_"));
    }

    #[test]
    fn length_finish_is_incomplete() {
        let out = resp(json!({
            "id": "c", "model": "m", "created": 1,
            "choices": [{"index": 0, "finish_reason": "length",
                         "message": {"role": "assistant", "content": "trunc"}}]
        }));
        assert_eq!(out["status"], "incomplete");
        assert_eq!(
            out["incomplete_details"],
            json!({"reason": "max_output_tokens"})
        );
        assert_eq!(out["output"][0]["status"], "incomplete");
        assert_eq!(out["usage"], Value::Null);
    }
}
