//! The two APIs spoken: OpenAI's chat completions, which most services and local programs have,
//! and Anthropic's Messages. Replies are streamed. The conversation is kept in the provider's own
//! format and replies go back to it exactly as they came, since some carry signed fields.

use std::sync::LazyLock;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Map, Value};

use super::{Endpoint, Provider};
use crate::core::strings::{t, tf};
use crate::core::UserError;

const ANTHROPIC_VERSION: &str = "2023-06-01";
const MAX_TOKENS: u32 = 16000;
/// Anthropic's models that can hand a refused request to another model by themselves.
const WITH_FALLBACK: [&str; 7] =
    ["claude-fable-5-2", "claude-fable-5-1", "claude-opus-5-6", "claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-6", "claude-sonnet-5-5"];

/// Its own client: a model on this computer may stay quiet for minutes before the first word.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(300))
        .build()
        .expect("HTTP client")
});

/// A tool as the model is told of it.
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Value,
}

/// One reply of the model.
#[derive(Debug)]
pub struct Turn {
    /// The reply as the conversation keeps it.
    pub message: Value,
    pub calls: Vec<Call>,
    pub refused: bool,
    /// Cut off by the length limit.
    pub cut: bool,
}

pub fn user_message(text: &str) -> Value {
    json!({ "role": "user", "content": text })
}

/// What the tools answered, as the messages that follow the model's calls.
pub fn results(provider: Provider, results: &[(Call, Result<Value, String>)]) -> Vec<Value> {
    let text = |result: &Result<Value, String>| match result {
        Ok(value) => value.to_string(),
        Err(why) => json!({ "error": why }).to_string(),
    };
    if provider == Provider::Anthropic {
        let blocks: Vec<Value> = results
            .iter()
            .map(|(call, result)| json!({ "type": "tool_result", "tool_use_id": call.id, "content": text(result), "is_error": result.is_err() }))
            .collect();
        vec![json!({ "role": "user", "content": blocks })]
    } else {
        results.iter().map(|(call, result)| json!({ "role": "tool", "tool_call_id": call.id, "content": text(result) })).collect()
    }
}

fn request(endpoint: &Endpoint, path: &str, body: Option<&Value>) -> reqwest::RequestBuilder {
    let url = format!("{}/{path}", endpoint.url);
    let mut request = match body {
        Some(body) => CLIENT.post(url).json(body),
        None => CLIENT.get(url),
    };
    if endpoint.provider == Provider::Anthropic {
        request = request.header("anthropic-version", ANTHROPIC_VERSION);
        if let Some(key) = &endpoint.key {
            request = request.header("x-api-key", key);
        }
        if body.is_some_and(|b| b.get("fallbacks").is_some()) {
            request = request.header("anthropic-beta", "server-side-fallback-2026-07-01");
        }
    } else if let Some(key) = &endpoint.key {
        request = request.bearer_auth(key);
    }
    request
}

async fn send(request: reqwest::RequestBuilder, endpoint: &Endpoint) -> anyhow::Result<reqwest::Response> {
    let response = request.send().await.map_err(|e| {
        log::warn!("assistant request failed: {}", e.without_url());
        let key = if endpoint.provider.local() { "ai_error_local" } else { "error_offline" };
        UserError(tf(key, &[&endpoint.url]))
    })?;
    let status = response.status().as_u16();
    if status < 400 {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    log::warn!("assistant: HTTP {status}: {}", body.chars().take(600).collect::<String>());
    let words = match status {
        401 | 403 => t("ai_error_key"),
        429 => t("ai_error_limit"),
        _ => tf("ai_error_server", &[&status, &error_text(&body)]),
    };
    Err(UserError(words).into())
}

/// The message inside a service's error body, short enough to show.
fn error_text(body: &str) -> String {
    let value: Value = serde_json::from_str(body).unwrap_or_default();
    // Gemini wraps its error in a list.
    let value = value.get(0).unwrap_or(&value);
    let text = value["error"]["message"].as_str().or_else(|| value["error"].as_str()).unwrap_or(body);
    text.chars().take(240).collect()
}

/// The models the provider offers that can hold this chat.
pub async fn models(endpoint: &Endpoint) -> anyhow::Result<Vec<String>> {
    let path = if endpoint.provider == Provider::Anthropic { "models?limit=1000" } else { "models" };
    let response = send(request(endpoint, path, None).timeout(Duration::from_secs(20)), endpoint).await?;
    let body: Value = response.json().await?;
    Ok(model_ids(endpoint.provider, &body))
}

fn model_ids(provider: Provider, body: &Value) -> Vec<String> {
    const NOT_CHAT: [&str; 9] = ["embed", "whisper", "tts", "dall-e", "moderation", "audio", "image", "realtime", "transcribe"];
    let list = body["data"].as_array().or_else(|| body["models"].as_array()).cloned().unwrap_or_default();
    let mut ids: Vec<String> = list
        .iter()
        // OpenRouter says which of its models take tools.
        .filter(|m| m["supported_parameters"].as_array().is_none_or(|p| p.iter().any(|v| v == "tools")))
        .filter_map(|m| m["id"].as_str().or_else(|| m["name"].as_str()))
        .map(|id| id.trim_start_matches("models/").to_string())
        .filter(|id| provider.local() || !NOT_CHAT.iter().any(|word| id.contains(word)))
        .collect();
    // Anthropic lists the newest first, which is worth keeping.
    if provider != Provider::Anthropic {
        ids.sort();
    }
    ids.dedup();
    ids
}

fn body(endpoint: &Endpoint, system: &str, tools: &[ToolSpec], history: &[Value]) -> Value {
    if endpoint.provider == Provider::Anthropic {
        let tools: Vec<Value> = tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.schema })).collect();
        let mut body = json!({
            "model": endpoint.model,
            "max_tokens": MAX_TOKENS,
            "system": system,
            "tools": tools,
            "messages": history,
            "stream": true,
            "cache_control": { "type": "ephemeral" },
        });
        if WITH_FALLBACK.contains(&endpoint.model.as_str()) {
            body["fallbacks"] = json!("default");
        }
        body
    } else {
        let tools: Vec<Value> = tools
            .iter()
            .map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.schema } }))
            .collect();
        let mut messages = vec![json!({ "role": "system", "content": system })];
        messages.extend_from_slice(history);
        json!({ "model": endpoint.model, "messages": messages, "tools": tools, "stream": true })
    }
}

/// Asks for the next reply, handing each piece of text to `on_text` as it comes.
pub async fn reply(
    endpoint: &Endpoint,
    system: &str,
    tools: &[ToolSpec],
    history: &[Value],
    mut on_text: impl FnMut(&str) + Send,
) -> anyhow::Result<Turn> {
    let body = body(endpoint, system, tools, history);
    let response = send(request(endpoint, if endpoint.provider == Provider::Anthropic { "messages" } else { "chat/completions" }, Some(&body)), endpoint).await?;
    let mut reader = Reader::new(endpoint.provider);
    let mut stream = response.bytes_stream();
    // Cut at line breaks only, so that no character is split in two.
    let mut pending = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            log::warn!("assistant stream failed: {}", e.without_url());
            UserError(t("ai_error_stream"))
        })?;
        pending.extend_from_slice(&chunk);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            reader.line(&String::from_utf8_lossy(&line), &mut on_text)?;
        }
    }
    reader.line(&String::from_utf8_lossy(&pending), &mut on_text)?;
    reader.finish()
}

/// Puts a streamed reply back together.
struct Reader {
    provider: Provider,
    text: String,
    /// OpenAI: the tool calls. Anthropic: every content block.
    parts: Vec<Value>,
    /// The JSON of each Anthropic block's input, which comes in pieces.
    inputs: Vec<String>,
    /// OpenRouter's reasoning, which its models want back.
    reasoning: Vec<Value>,
    stop: String,
    ended: bool,
}

impl Reader {
    fn new(provider: Provider) -> Self {
        Self { provider, text: String::new(), parts: Vec::new(), inputs: Vec::new(), reasoning: Vec::new(), stop: String::new(), ended: false }
    }

    fn line(&mut self, line: &str, on_text: &mut impl FnMut(&str)) -> anyhow::Result<()> {
        let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else { return Ok(()) };
        if data == "[DONE]" {
            self.ended = true;
            return Ok(());
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else { return Ok(()) };
        if event.get("error").is_some_and(|e| !e.is_null()) {
            return Err(UserError(tf("ai_error_server", &[&"stream", &error_text(data)])).into());
        }
        if self.provider == Provider::Anthropic {
            self.anthropic(&event, on_text);
        } else {
            self.openai(&event, on_text);
        }
        Ok(())
    }

    fn openai(&mut self, event: &Value, on_text: &mut impl FnMut(&str)) {
        let choice = &event["choices"][0];
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.stop = reason.into();
            self.ended = true;
        }
        let delta = &choice["delta"];
        if let Some(text) = delta["content"].as_str().filter(|s| !s.is_empty()) {
            self.text.push_str(text);
            on_text(text);
        }
        if let Some(details) = delta["reasoning_details"].as_array() {
            self.reasoning.extend(details.iter().cloned());
        }
        for piece in delta["tool_calls"].as_array().into_iter().flatten() {
            let id = piece["id"].as_str().filter(|s| !s.is_empty());
            // Gemini leaves the index out: a new id is then a new call.
            let index = piece["index"].as_u64().map(|i| i as usize).unwrap_or_else(|| {
                match id.and_then(|id| self.parts.iter().position(|p| p["id"] == id)) {
                    Some(found) => found,
                    None if id.is_some() => self.parts.len(),
                    None => self.parts.len().saturating_sub(1),
                }
            });
            while self.parts.len() <= index {
                self.parts.push(json!({ "id": "", "type": "function", "function": { "name": "", "arguments": "" } }));
            }
            let call = &mut self.parts[index];
            if let Some(id) = id {
                call["id"] = json!(id);
            }
            if let Some(name) = piece["function"]["name"].as_str().filter(|s| !s.is_empty()) {
                call["function"]["name"] = json!(name);
            }
            if let Some(more) = piece["function"]["arguments"].as_str() {
                let whole = format!("{}{more}", call["function"]["arguments"].as_str().unwrap_or_default());
                call["function"]["arguments"] = json!(whole);
            }
            // Signatures and the like, which go back untouched.
            if let Some(extra) = piece.get("extra_content") {
                call["extra_content"] = extra.clone();
            }
        }
    }

    fn anthropic(&mut self, event: &Value, on_text: &mut impl FnMut(&str)) {
        let index = event["index"].as_u64().unwrap_or(0) as usize;
        match event["type"].as_str().unwrap_or_default() {
            "content_block_start" => {
                while self.parts.len() <= index {
                    self.parts.push(Value::Null);
                    self.inputs.push(String::new());
                }
                self.parts[index] = event["content_block"].clone();
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let Some(block) = self.parts.get_mut(index) else { return };
                let append = |block: &mut Value, field: &str, more: &str| {
                    let whole = format!("{}{more}", block[field].as_str().unwrap_or_default());
                    block[field] = json!(whole);
                };
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let text = delta["text"].as_str().unwrap_or_default();
                        append(block, "text", text);
                        self.text.push_str(text);
                        on_text(text);
                    }
                    "input_json_delta" => self.inputs[index].push_str(delta["partial_json"].as_str().unwrap_or_default()),
                    "thinking_delta" => append(block, "thinking", delta["thinking"].as_str().unwrap_or_default()),
                    "signature_delta" => append(block, "signature", delta["signature"].as_str().unwrap_or_default()),
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let Some(input) = self.inputs.get(index).filter(|s| !s.is_empty()) {
                    self.parts[index]["input"] = serde_json::from_str(input).unwrap_or_else(|_| Value::Object(Map::new()));
                }
            }
            "message_delta" => {
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    self.stop = reason.into();
                }
            }
            "message_stop" => self.ended = true,
            _ => {}
        }
    }

    fn finish(self) -> anyhow::Result<Turn> {
        if !self.ended {
            return Err(UserError(t("ai_error_stream")).into());
        }
        let refused = self.stop == "refusal" || self.stop == "content_filter";
        let cut = self.stop == "length" || self.stop == "max_tokens";
        if self.provider == Provider::Anthropic {
            let mut content = self.parts;
            // What came before a fallback block is from the model that refused.
            if let Some(at) = content.iter().rposition(|b| b["type"] == "fallback") {
                let mut place = 0;
                content.retain(|b| {
                    let stale = place < at && matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking" | "tool_use"));
                    place += 1;
                    !stale
                });
            }
            content.retain(|b| !b.is_null() && !(b["type"] == "text" && b["text"] == ""));
            let calls = content
                .iter()
                .filter(|b| b["type"] == "tool_use")
                .map(|b| Call {
                    id: b["id"].as_str().unwrap_or_default().into(),
                    name: b["name"].as_str().unwrap_or_default().into(),
                    input: b["input"].clone(),
                })
                .collect();
            Ok(Turn { message: json!({ "role": "assistant", "content": content }), calls, refused, cut })
        } else {
            let mut parts = self.parts;
            let mut calls = Vec::new();
            for (i, part) in parts.iter_mut().enumerate() {
                // Some local programs send no id, and the answer has to name one.
                if part["id"] == "" {
                    part["id"] = json!(format!("call_{i}"));
                }
                let arguments = part["function"]["arguments"].as_str().unwrap_or_default();
                let input = if arguments.trim().is_empty() {
                    json!({})
                } else {
                    // Kept as text when unreadable: the tool then says what is wrong.
                    serde_json::from_str(arguments).unwrap_or_else(|_| json!(arguments))
                };
                if input.is_string() || arguments.trim().is_empty() {
                    part["function"]["arguments"] = json!("{}");
                }
                calls.push(Call {
                    id: part["id"].as_str().unwrap_or_default().into(),
                    name: part["function"]["name"].as_str().unwrap_or_default().into(),
                    input,
                });
            }
            let mut message = json!({ "role": "assistant", "content": self.text });
            if !parts.is_empty() {
                message["tool_calls"] = Value::Array(parts);
            }
            if !self.reasoning.is_empty() {
                message["reasoning_details"] = Value::Array(self.reasoning);
            }
            Ok(Turn { message, calls, refused, cut })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(provider: Provider, events: &[Value]) -> (String, Turn) {
        let mut reader = Reader::new(provider);
        let mut shown = String::new();
        for event in events {
            reader.line(&format!("data: {event}\r\n"), &mut |t| shown.push_str(t)).unwrap();
        }
        (shown, reader.finish().unwrap())
    }

    #[test]
    fn openai_calls_come_in_pieces() {
        let delta = |d: Value| json!({ "choices": [{ "delta": d }] });
        let (shown, turn) = read(
            Provider::OpenAi,
            &[
                delta(json!({ "content": "Vou " })),
                delta(json!({ "content": "tocar" })),
                delta(json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "play", "arguments": "{\"refs\":" } }] })),
                delta(json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "[\"s1\"]}" } }] })),
                json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
            ],
        );
        assert_eq!(shown, "Vou tocar");
        assert_eq!(turn.calls, [Call { id: "a".into(), name: "play".into(), input: json!({ "refs": ["s1"] }) }]);
        assert_eq!(turn.message["tool_calls"][0]["function"]["arguments"], "{\"refs\":[\"s1\"]}");
    }

    #[test]
    fn gemini_calls_without_index_keep_their_signature() {
        let call = |id: &str, name: &str| json!({ "id": id, "function": { "name": name, "arguments": "{}" }, "extra_content": { "google": { "thought_signature": id } } });
        let (_, turn) = read(
            Provider::Gemini,
            &[json!({ "choices": [{ "delta": { "tool_calls": [call("x", "get_state"), call("y", "my_taste")] }, "finish_reason": "stop" }] })],
        );
        assert_eq!(turn.calls.len(), 2);
        assert_eq!(turn.message["tool_calls"][1]["extra_content"]["google"]["thought_signature"], "y");
    }

    #[test]
    fn anthropic_blocks_go_back_as_they_came() {
        let start = |i: u32, block: Value| json!({ "type": "content_block_start", "index": i, "content_block": block });
        let delta = |i: u32, d: Value| json!({ "type": "content_block_delta", "index": i, "delta": d });
        let stop = |i: u32| json!({ "type": "content_block_stop", "index": i });
        let (shown, turn) = read(
            Provider::Anthropic,
            &[
                start(0, json!({ "type": "thinking", "thinking": "", "signature": "" })),
                delta(0, json!({ "type": "signature_delta", "signature": "abc" })),
                stop(0),
                start(1, json!({ "type": "text", "text": "" })),
                delta(1, json!({ "type": "text_delta", "text": "Pronto" })),
                stop(1),
                start(2, json!({ "type": "tool_use", "id": "t1", "name": "play", "input": {} })),
                delta(2, json!({ "type": "input_json_delta", "partial_json": "{\"liked\":true}" })),
                stop(2),
                json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" } }),
                json!({ "type": "message_stop" }),
            ],
        );
        assert_eq!(shown, "Pronto");
        assert_eq!(turn.message["content"][0]["signature"], "abc");
        assert_eq!(turn.calls[0].input, json!({ "liked": true }));
    }

    #[test]
    fn a_stream_cut_short_is_an_error() {
        let mut reader = Reader::new(Provider::OpenAi);
        reader.line("data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}", &mut |_| {}).unwrap();
        assert!(reader.finish().is_err());
    }

    #[test]
    fn lists_only_models_that_can_chat() {
        let body = json!({ "data": [{ "id": "models/gemini-b" }, { "id": "text-embedding-1" }, { "id": "a" }, { "id": "c", "supported_parameters": ["temperature"] }] });
        assert_eq!(model_ids(Provider::Gemini, &body), ["a", "gemini-b"]);
    }
}
