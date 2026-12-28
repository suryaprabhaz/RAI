//! Model clients with native tool calling for the three provider dialects RAI
//! supports: OpenAI-compatible (OpenAI, Groq, NVIDIA, Ollama, LM Studio, custom),
//! Anthropic Messages and Google Gemini.

use super::{Msg, TaskHandle, ToolCall, ToolDef};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

/// Resolved model connection for one agent task.
#[derive(Clone, Debug)]
pub struct ModelTarget {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub api_key: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelReply {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
}

/// Maps a frontend provider id to the wire dialect we speak.
pub fn dialect(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "anthropic",
        "gemini" => "gemini",
        _ => "openai",
    }
}

/// Sensible endpoint when a provider is configured without a base URL.
pub fn default_base_url(provider: &str) -> &'static str {
    match provider {
        "gemini" => "https://generativelanguage.googleapis.com/v1beta",
        "anthropic" => "https://api.anthropic.com/v1",
        "openai" => "https://api.openai.com/v1",
        "groq" => "https://api.groq.com/openai/v1",
        "nvidia" => "https://integrate.api.nvidia.com/v1",
        "ollama" => "http://127.0.0.1:11434/v1",
        "lmstudio" => "http://127.0.0.1:1234/v1",
        _ => "https://api.openai.com/v1",
    }
}

// ---------------------------------------------------------------------------
// Request bodies
// ---------------------------------------------------------------------------

fn image_block_openai(media_type: &str, data: &str) -> Value {
    json!({
        "type": "image_url",
        "image_url": { "url": format!("data:{media_type};base64,{data}") }
    })
}

pub fn openai_body(model: &str, messages: &[Msg], tools: &[ToolDef]) -> Value {
    let mut api: Vec<Value> = Vec::new();
    for message in messages {
        match message {
            Msg::System(text) => {
                api.push(json!({ "role": "system", "content": text }));
            }
            Msg::User { text, images } => {
                if images.is_empty() {
                    api.push(json!({ "role": "user", "content": text }));
                } else {
                    let mut parts: Vec<Value> = Vec::new();
                    if !text.trim().is_empty() {
                        parts.push(json!({ "type": "text", "text": text }));
                    }
                    for (media_type, data) in images {
                        parts.push(image_block_openai(media_type, data));
                    }
                    api.push(json!({ "role": "user", "content": parts }));
                }
            }
            Msg::Assistant { text, tool_calls } => {
                if tool_calls.is_empty() {
                    api.push(json!({ "role": "assistant", "content": text }));
                } else {
                    let calls: Vec<Value> = tool_calls
                        .iter()
                        .map(|call| {
                            json!({
                                "id": call.id,
                                "type": "function",
                                "function": {
                                    "name": call.name,
                                    "arguments": call.arguments.to_string()
                                }
                            })
                        })
                        .collect();
                    let content = if text.trim().is_empty() {
                        Value::Null
                    } else {
                        Value::String(text.clone())
                    };
                    api.push(json!({ "role": "assistant", "content": content, "tool_calls": calls }));
                }
            }
            Msg::ToolResult {
                call_id,
                text,
                images,
                ..
            } => {
                api.push(json!({ "role": "tool", "tool_call_id": call_id, "content": text }));
                // OpenAI tool messages are text-only; screenshots follow as a
                // user message the model can look at before the next decision.
                if !images.is_empty() {
                    let mut parts: Vec<Value> = vec![json!({
                        "type": "text",
                        "text": "Image returned by the tool call above:"
                    })];
                    for (media_type, data) in images {
                        parts.push(image_block_openai(media_type, data));
                    }
                    api.push(json!({ "role": "user", "content": parts }));
                }
            }
        }
    }
    let mut body = json!({
        "model": model,
        "messages": api,
        "stream": false
    });
    if !tools.is_empty() {
        let defs: Vec<Value> = tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters
                    }
                })
            })
            .collect();
        body["tools"] = json!(defs);
        body["tool_choice"] = json!("auto");
    }
    body
}

fn image_block_anthropic(media_type: &str, data: &str) -> Value {
    json!({
        "type": "image",
        "source": { "type": "base64", "media_type": media_type, "data": data }
    })
}

fn push_anthropic(api: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    let merge = api
        .last()
        .map(|last| last.get("role").and_then(|v| v.as_str()) == Some(role))
        .unwrap_or(false);
    if merge {
        if let Some(content) = api
            .last_mut()
            .and_then(|last| last.get_mut("content"))
            .and_then(|content| content.as_array_mut())
        {
            content.extend(blocks);
            return;
        }
    }
    api.push(json!({ "role": role, "content": blocks }));
}

pub fn anthropic_body(model: &str, messages: &[Msg], tools: &[ToolDef]) -> Value {
    let mut system = String::new();
    let mut api: Vec<Value> = Vec::new();
    for message in messages {
        match message {
            Msg::System(text) => {
                if !system.is_empty() {
                    system.push_str("\n\n");
                }
                system.push_str(text);
            }
            Msg::User { text, images } => {
                let mut blocks: Vec<Value> = Vec::new();
                if !text.trim().is_empty() {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                for (media_type, data) in images {
                    blocks.push(image_block_anthropic(media_type, data));
                }
                push_anthropic(&mut api, "user", blocks);
            }
            Msg::Assistant { text, tool_calls } => {
                let mut blocks: Vec<Value> = Vec::new();
                if !text.trim().is_empty() {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                for call in tool_calls {
                    let input = if call.arguments.is_object() {
                        call.arguments.clone()
                    } else {
                        json!({})
                    };
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.name,
                        "input": input
                    }));
                }
                push_anthropic(&mut api, "assistant", blocks);
            }
            Msg::ToolResult {
                call_id,
                text,
                images,
                ..
            } => {
                let mut content: Vec<Value> = vec![json!({ "type": "text", "text": text })];
                for (media_type, data) in images {
                    content.push(image_block_anthropic(media_type, data));
                }
                push_anthropic(
                    &mut api,
                    "user",
                    vec![json!({
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "content": content
                    })],
                );
            }
        }
    }
    let mut body = json!({
        "model": model,
        "max_tokens": 4096,
        "messages": api
    });
    if !system.trim().is_empty() {
        body["system"] = json!(system);
    }
    if !tools.is_empty() {
        let defs: Vec<Value> = tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.parameters
                })
            })
            .collect();
        body["tools"] = json!(defs);
        body["tool_choice"] = json!({ "type": "auto" });
    }
    body
}

fn push_gemini(contents: &mut Vec<Value>, role: &str, parts: Vec<Value>) {
    if parts.is_empty() {
        return;
    }
    let merge = contents
        .last()
        .map(|last| last.get("role").and_then(|v| v.as_str()) == Some(role))
        .unwrap_or(false);
    if merge {
        if let Some(existing) = contents
            .last_mut()
            .and_then(|last| last.get_mut("parts"))
            .and_then(|parts| parts.as_array_mut())
        {
            existing.extend(parts);
            return;
        }
    }
    contents.push(json!({ "role": role, "parts": parts }));
}

fn inline_data(media_type: &str, data: &str) -> Value {
    json!({ "inlineData": { "mimeType": media_type, "data": data } })
}

pub fn gemini_body(model: &str, messages: &[Msg], tools: &[ToolDef]) -> Value {
    let mut system = String::new();
    let mut contents: Vec<Value> = Vec::new();
    for message in messages {
        match message {
            Msg::System(text) => {
                if !system.is_empty() {
                    system.push_str("\n\n");
                }
                system.push_str(text);
            }
            Msg::User { text, images } => {
                let mut parts: Vec<Value> = Vec::new();
                if !text.trim().is_empty() {
                    parts.push(json!({ "text": text }));
                }
                for (media_type, data) in images {
                    parts.push(inline_data(media_type, data));
                }
                push_gemini(&mut contents, "user", parts);
            }
            Msg::Assistant { text, tool_calls } => {
                let mut parts: Vec<Value> = Vec::new();
                if !text.trim().is_empty() {
                    parts.push(json!({ "text": text }));
                }
                for call in tool_calls {
                    let args = if call.arguments.is_object() {
                        call.arguments.clone()
                    } else {
                        json!({})
                    };
                    let mut part = json!({ "functionCall": { "name": call.name, "args": args } });
                    // Gemini 3 models attach a thought signature to function
                    // calls and require it to be echoed back verbatim.
                    if let Some(signature) = &call.signature {
                        part["thoughtSignature"] = json!(signature);
                    }
                    parts.push(part);
                }
                push_gemini(&mut contents, "model", parts);
            }
            Msg::ToolResult {
                name,
                text,
                images,
                ..
            } => {
                let mut parts: Vec<Value> = vec![json!({
                    "functionResponse": { "name": name, "response": { "result": text } }
                })];
                for (media_type, data) in images {
                    parts.push(inline_data(media_type, data));
                }
                push_gemini(&mut contents, "user", parts);
            }
        }
    }
    let mut body = json!({ "contents": contents });
    if !system.trim().is_empty() {
        body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
    }
    if !tools.is_empty() {
        let declarations: Vec<Value> = tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters
                })
            })
            .collect();
        body["tools"] = json!([{ "functionDeclarations": declarations }]);
        body["toolConfig"] = json!({ "functionCallingConfig": { "mode": "AUTO" } });
    }
    // The model name is carried in the URL for Gemini.
    let _ = model;
    body
}

// ---------------------------------------------------------------------------
// Response parsing
// ---------------------------------------------------------------------------

fn parse_openai_response(value: &Value) -> Result<ModelReply, String> {
    let message = value
        .pointer("/choices/0/message")
        .ok_or_else(|| "The model returned no message.".to_string())?;
    let text = match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(|v| v.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    let mut tool_calls = Vec::new();
    if let Some(calls) = message.get("tool_calls").and_then(|v| v.as_array()) {
        for call in calls {
            let Some(name) = call
                .pointer("/function/name")
                .and_then(|v| v.as_str())
                .filter(|name| !name.trim().is_empty())
            else {
                continue;
            };
            let raw = call
                .pointer("/function/arguments")
                .and_then(|v| v.as_str())
                .unwrap_or("{}");
            let arguments = match serde_json::from_str::<Value>(raw) {
                Ok(parsed) if parsed.is_object() => parsed,
                Ok(_) => json!({ "_parse_error": "Tool arguments must be a JSON object." }),
                Err(_) => json!({ "_parse_error": format!("Tool arguments were not valid JSON: {raw}") }),
            };
            let id = call
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
            tool_calls.push(ToolCall {
                id,
                name: name.to_string(),
                arguments,
                signature: None,
            });
        }
    }
    Ok(ModelReply { text, tool_calls })
}

fn parse_anthropic_response(value: &Value) -> Result<ModelReply, String> {
    let blocks = value
        .get("content")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "The model returned no content.".to_string())?;
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for block in blocks {
        match block.get("type").and_then(|v| v.as_str()) {
            Some("text") => {
                if let Some(chunk) = block.get("text").and_then(|v| v.as_str()) {
                    text.push_str(chunk);
                }
            }
            Some("tool_use") => {
                let Some(name) = block.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let id = block
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let arguments = block
                    .get("input")
                    .cloned()
                    .filter(|input| input.is_object())
                    .unwrap_or_else(|| json!({}));
                tool_calls.push(ToolCall {
                    id,
                    name: name.to_string(),
                    arguments,
                    signature: None,
                });
            }
            _ => {}
        }
    }
    Ok(ModelReply { text, tool_calls })
}

fn parse_gemini_response(value: &Value) -> Result<ModelReply, String> {
    let parts = value
        .pointer("/candidates/0/content/parts")
        .and_then(|v| v.as_array());
    let Some(parts) = parts else {
        // Surface blocked prompts / safety filters clearly.
        if let Some(reason) = value
            .pointer("/promptFeedback/blockReason")
            .and_then(|v| v.as_str())
        {
            return Err(format!("Gemini blocked the request ({reason})."));
        }
        if let Some(reason) = value
            .pointer("/candidates/0/finishReason")
            .and_then(|v| v.as_str())
        {
            return Err(format!("Gemini returned no content ({reason})."));
        }
        return Err("Gemini returned no content.".to_string());
    };
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        if let Some(call) = part.get("functionCall") {
            let Some(name) = call.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let arguments = call
                .get("args")
                .cloned()
                .filter(|args| args.is_object())
                .unwrap_or_else(|| json!({}));
            let signature = part
                .get("thoughtSignature")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            tool_calls.push(ToolCall {
                id: format!("gemini_{index}_{name}"),
                name: name.to_string(),
                arguments,
                signature,
            });
        } else if let Some(chunk) = part.get("text").and_then(|v| v.as_str()) {
            if part.get("thought").and_then(|v| v.as_bool()) != Some(true) {
                text.push_str(chunk);
            }
        }
    }
    Ok(ModelReply { text, tool_calls })
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

fn http_client() -> Result<reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // Provider-specific key headers must never follow a redirect.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("RAI Desktop/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Could not initialise the HTTP client: {e}"))?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

async fn send_cancellable(
    request: reqwest::RequestBuilder,
    handle: &TaskHandle,
    timeout: Duration,
) -> Result<Value, String> {
    // Keep polling for cancellation through the last response chunk, even
    // when the server has already sent success headers and then stalled.
    let mut pending = Box::pin(tokio::time::timeout(timeout, fetch(request)));
    loop {
        if let Some(reason) = handle.stop_reason() {
            return Err(reason);
        }
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(150), &mut pending).await {
            return result.unwrap_or_else(|_| {
                Err("The model took too long to respond. Check the connection or try a smaller model.".into())
            });
        }
    }
}

async fn fetch(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let mut response = request.send().await
        .map_err(|e| format!("Could not reach the AI provider: {}", e.without_url()))?;
    let status = response.status();
    let limit = if status.is_success() { 16 * 1024 * 1024 } else { 64 * 1024 };
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await
        .map_err(|e| format!("Could not read the provider response: {}", e.without_url()))?
    {
        if chunk.len() > limit - body.len() {
            return Err(format!("The provider response exceeded {limit} bytes (HTTP {status})."));
        }
        body.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        return Err(provider_error(status, &String::from_utf8_lossy(&body)));
    }
    serde_json::from_slice(&body)
        .map_err(|e| format!("The provider returned an unreadable response: {e}"))
}

fn provider_error(status: reqwest::StatusCode, body: &str) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let message = parsed.as_ref()
        .and_then(|value| value.pointer("/error/message"))
        .and_then(Value::as_str)
        .unwrap_or(body);
    let snippet: String = message.trim().chars().take(600).collect();
    if snippet.is_empty() {
        format!("The provider returned HTTP {status}.")
    } else {
        format!("The provider returned HTTP {status}: {snippet}")
    }
}

pub async fn complete(
    target: &ModelTarget,
    messages: &[Msg],
    tools: &[ToolDef],
    handle: &TaskHandle,
) -> Result<ModelReply, String> {
    if target.model.trim().is_empty() {
        return Err("Configure a model for the agent before starting a task.".into());
    }
    let base = if target.base_url.trim().is_empty() {
        default_base_url(&target.provider).to_string()
    } else {
        target.base_url.trim().trim_end_matches('/').to_string()
    };
    let client = http_client()?;
    let timeout = Duration::from_secs(150);
    match dialect(&target.provider) {
        "anthropic" => {
            let body = anthropic_body(&target.model, messages, tools);
            let request = client
                .post(format!("{base}/messages"))
                .header("x-api-key", &target.api_key)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .json(&body);
            let value = send_cancellable(request, handle, timeout).await?;
            parse_anthropic_response(&value)
        }
        "gemini" => {
            let model = target.model.trim().trim_start_matches("models/");
            let body = gemini_body(model, messages, tools);
            let request = client
                .post(format!("{base}/models/{model}:generateContent"))
                .header("x-goog-api-key", &target.api_key)
                .json(&body);
            let value = send_cancellable(request, handle, timeout).await?;
            parse_gemini_response(&value)
        }
        _ => {
            let body = openai_body(&target.model, messages, tools);
            let mut request = client
                .post(format!("{base}/chat/completions"))
                .header("content-type", "application/json")
                .json(&body);
            if !target.api_key.trim().is_empty() {
                request = request.bearer_auth(target.api_key.trim());
            }
            let value = send_cancellable(request, handle, timeout).await?;
            parse_openai_response(&value)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_diagnostics_bound_structured_and_plain_text_errors() {
        let message = "文".repeat(700);
        let body = json!({"error":{"message":message}}).to_string();
        let status = reqwest::StatusCode::BAD_REQUEST;
        let expected = format!("The provider returned HTTP {status}: {}", "文".repeat(600));
        assert_eq!(provider_error(status, &body), expected);
        assert_eq!(provider_error(status, &message), expected);
    }

    fn tool() -> ToolDef {
        ToolDef {
            name: "click".into(),
            description: "Click at a point".into(),
            parameters: json!({
                "type": "object",
                "properties": { "x": { "type": "number" }, "y": { "type": "number" } },
                "required": ["x", "y"]
            }),
        }
    }

    fn image_msg() -> Msg {
        Msg::User {
            text: "Open Notepad".into(),
            images: vec![("image/png".into(), "AAAA".into())],
        }
    }

    #[test]
    fn dialects_are_mapped_from_provider_ids() {
        assert_eq!(dialect("anthropic"), "anthropic");
        assert_eq!(dialect("gemini"), "gemini");
        assert_eq!(dialect("ollama"), "openai");
        assert_eq!(default_base_url("groq"), "https://api.groq.com/openai/v1");
    }

    #[test]
    fn openai_body_carries_tools_and_images() {
        let messages = vec![
            Msg::System("be careful".into()),
            image_msg(),
            Msg::Assistant {
                text: String::new(),
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "click".into(),
                    arguments: json!({ "x": 10, "y": 20 }),
                    signature: None,
                }],
            },
            Msg::ToolResult {
                call_id: "call_1".into(),
                name: "click".into(),
                text: "Clicked".into(),
                images: vec![],
            },
        ];
        let body = openai_body("gpt-test", &messages, &[tool()]);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"][1]["type"], "image_url");
        assert_eq!(body["messages"][2]["tool_calls"][0]["function"]["name"], "click");
        assert_eq!(body["messages"][3]["role"], "tool");
        assert_eq!(body["tools"][0]["function"]["name"], "click");
        assert_eq!(body["tool_choice"], "auto");
    }

    #[test]
    fn anthropic_body_merges_consecutive_tool_results_into_user_blocks() {
        let messages = vec![
            Msg::System("rules".into()),
            image_msg(),
            Msg::Assistant {
                text: "Working".into(),
                tool_calls: vec![
                    ToolCall {
                        id: "a".into(),
                        name: "click".into(),
                        arguments: json!({ "x": 1 }),
                        signature: None,
                    },
                    ToolCall {
                        id: "b".into(),
                        name: "click".into(),
                        arguments: json!({ "x": 2 }),
                        signature: None,
                    },
                ],
            },
            Msg::ToolResult {
                call_id: "a".into(),
                name: "click".into(),
                text: "ok".into(),
                images: vec![],
            },
            Msg::ToolResult {
                call_id: "b".into(),
                name: "click".into(),
                text: "ok".into(),
                images: vec![],
            },
        ];
        let body = anthropic_body("claude-test", &messages, &[tool()]);
        assert_eq!(body["system"], "rules");
        // user, assistant, user (two tool_results merged)
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
        assert_eq!(body["messages"][2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(body["tools"][0]["input_schema"]["required"][0], "x");
        assert_eq!(body["tool_choice"]["type"], "auto");
    }

    #[test]
    fn gemini_body_wraps_function_responses_and_echoes_signatures() {
        let messages = vec![
            Msg::System("rules".into()),
            image_msg(),
            Msg::Assistant {
                text: String::new(),
                tool_calls: vec![ToolCall {
                    id: "gemini_0_click".into(),
                    name: "click".into(),
                    arguments: json!({ "x": 1, "y": 2 }),
                    signature: Some("sig-123".into()),
                }],
            },
            Msg::ToolResult {
                call_id: "gemini_0_click".into(),
                name: "click".into(),
                text: "Clicked".into(),
                images: vec![("image/png".into(), "BBBB".into())],
            },
        ];
        let body = gemini_body("gemini-test", &messages, &[tool()]);
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "rules");
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(contents[0]["role"], "user");
        assert_eq!(contents[0]["parts"][1]["inlineData"]["mimeType"], "image/png");
        assert_eq!(contents[1]["parts"][0]["thoughtSignature"], "sig-123");
        assert_eq!(contents[1]["parts"][0]["functionCall"]["name"], "click");
        assert_eq!(contents[2]["parts"][0]["functionResponse"]["name"], "click");
        assert_eq!(contents[2]["parts"][1]["inlineData"]["data"], "BBBB");
        assert_eq!(
            body["tools"][0]["functionDeclarations"][0]["name"],
            "click"
        );
        assert_eq!(body["toolConfig"]["functionCallingConfig"]["mode"], "AUTO");
    }

    #[test]
    fn parses_tool_calls_from_all_three_dialects() {
        let openai = parse_openai_response(&json!({
            "choices": [{ "message": {
                "content": "On it",
                "tool_calls": [{
                    "id": "call_9",
                    "type": "function",
                    "function": { "name": "click", "arguments": "{\"x\": 5, \"y\": 6}" }
                }]
            } }]
        }))
        .unwrap();
        assert_eq!(openai.text, "On it");
        assert_eq!(openai.tool_calls[0].arguments, json!({ "x": 5, "y": 6 }));

        let bad_args = parse_openai_response(&json!({
            "choices": [{ "message": { "content": null, "tool_calls": [{
                "id": "call_1", "function": { "name": "click", "arguments": "not json" }
            }] } }]
        }))
        .unwrap();
        assert!(bad_args.tool_calls[0].arguments["_parse_error"].is_string());

        let anthropic = parse_anthropic_response(&json!({
            "content": [
                { "type": "text", "text": "Step one" },
                { "type": "tool_use", "id": "toolu_1", "name": "click", "input": { "x": 3 } }
            ]
        }))
        .unwrap();
        assert_eq!(anthropic.text, "Step one");
        assert_eq!(anthropic.tool_calls[0].id, "toolu_1");

        let gemini = parse_gemini_response(&json!({
            "candidates": [{ "content": { "parts": [
                { "text": "thinking", "thought": true },
                { "text": "Clicking" },
                { "functionCall": { "name": "click", "args": { "x": 7 } }, "thoughtSignature": "abc" }
            ] } }]
        }))
        .unwrap();
        assert_eq!(gemini.text, "Clicking");
        assert_eq!(gemini.tool_calls[0].signature.as_deref(), Some("abc"));
        assert!(parse_gemini_response(&json!({ "promptFeedback": { "blockReason": "SAFETY" } })).is_err());
    }
}
