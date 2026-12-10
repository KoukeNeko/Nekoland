//! Stdio JSON-RPC 2.0 MCP server exposing Nekoland's background agent tools.

use std::io::{BufRead, Write};

use common::agent::MouseButton;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ladder::{ActionOutcome, AgentBackend, AgentSession, CoordSpace};

const PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Deserialize)]
struct RpcRequest {
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<RpcError>,
}

#[derive(Serialize)]
struct RpcError {
    code: i64,
    message: String,
}

/// Runs the stdio newline-delimited JSON-RPC 2.0 loop until EOF.
pub fn run_stdio<B: AgentBackend, R: BufRead, W: Write>(
    session: &mut AgentSession<B>,
    reader: R,
    mut writer: W,
) -> std::io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(session, trimmed) {
            let bytes = serde_json::to_vec(&reply).map_err(std::io::Error::other)?;
            writer.write_all(&bytes)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

/// Handles one JSON-RPC line, returning `None` for notifications with no `id`.
pub fn handle_line<B: AgentBackend>(session: &mut AgentSession<B>, raw: &str) -> Option<Value> {
    let req: RpcRequest = match serde_json::from_str(raw) {
        Ok(req) => req,
        Err(err) => {
            return Some(json_err(Value::Null, -32700, format!("parse error: {err}")));
        }
    };
    let id = req.id?;
    let response = match req.method.as_str() {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": "nekoland-agent", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => Ok(handle_tool_call(session, &req.params)),
        "notifications/initialized" => return None,
        other => Err((-32601, format!("unknown method: {other}"))),
    };
    Some(match response {
        Ok(result) => json_ok(id, result),
        Err((code, message)) => json_err(id, code, message),
    })
}

fn json_ok(id: Value, result: Value) -> Value {
    serde_json::to_value(RpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(result),
        error: None,
    })
    .unwrap_or(Value::Null)
}

fn json_err(id: Value, code: i64, message: impl Into<String>) -> Value {
    serde_json::to_value(RpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(RpcError {
            code,
            message: message.into(),
        }),
    })
    .unwrap_or(Value::Null)
}

fn tool_definitions() -> Vec<Value> {
    let mut tools = observation_tools();
    tools.extend(pointer_tools());
    tools.extend(keyboard_tools());
    tools
}

fn observation_tools() -> Vec<Value> {
    vec![
        tool_spec(
            "list_windows",
            "List open windows with metadata, workspace, and occlusion state.",
            json!({"type": "object", "properties": {}}),
            &[],
        ),
        tool_spec(
            "agent_status",
            "Return compositor background-agent pause, lock, and session status.",
            json!({"type": "object", "properties": {}}),
            &[],
        ),
        tool_spec(
            "get_window_state",
            "Read sparse AT-SPI2 outline with e1..eN refs and optional offscreen window PNG screenshot.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "string", "description": "Window id, app_id, or title substring" },
                    "screenshot": { "type": "boolean", "default": true },
                    "include_popups": { "type": "boolean", "default": false },
                    "max_depth": { "type": "integer" }
                }
            }),
            &["window"],
        ),
    ]
}

fn coord_space_schema() -> Value {
    json!({ "type": "string", "enum": ["logical", "screenshot"] })
}

fn button_schema() -> Value {
    json!({ "type": "string", "enum": ["left", "right", "middle"] })
}

fn pointer_tools() -> Vec<Value> {
    vec![
        tool_spec(
            "click",
            "Click an element ref_id (AT-SPI2 semantic action first) or coordinates without stealing focus.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "string" },
                    "ref_id": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "coord_space": coord_space_schema(),
                    "button": button_schema(),
                    "count": { "type": "integer", "minimum": 1, "maximum": 3 }
                }
            }),
            &["window"],
        ),
        tool_spec(
            "hover",
            "Move the background agent pointer over an element ref or window coordinates.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "string" },
                    "ref_id": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "coord_space": coord_space_schema(),
                    "hold_hover": { "type": "boolean", "default": false }
                }
            }),
            &["window"],
        ),
        tool_spec(
            "scroll",
            "Send wheel scroll notches (dx, dy) inside a window without moving the human cursor.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "string" },
                    "ref_id": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "dx": { "type": "number", "default": 0 },
                    "dy": { "type": "number", "default": -3 },
                    "coord_space": coord_space_schema()
                }
            }),
            &["window"],
        ),
        tool_spec(
            "drag",
            "Drag between two points inside a window in the background.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "string" },
                    "from_x": { "type": "number" },
                    "from_y": { "type": "number" },
                    "to_x": { "type": "number" },
                    "to_y": { "type": "number" },
                    "coord_space": coord_space_schema(),
                    "button": button_schema(),
                    "steps": { "type": "integer", "minimum": 1, "maximum": 32 }
                }
            }),
            &["window", "from_x", "from_y", "to_x", "to_y"],
        ),
    ]
}

fn keyboard_tools() -> Vec<Value> {
    vec![
        tool_spec(
            "type_text",
            "Type arbitrary UTF-8 text via AT-SPI2 EditableText or background Wayland/XKB input.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "string" },
                    "text": { "type": "string" },
                    "ref_id": { "type": "string" },
                    "replace": { "type": "boolean", "default": false },
                    "submit": { "type": "boolean", "default": false }
                }
            }),
            &["window", "text"],
        ),
        tool_spec(
            "press_key",
            "Send a key or modifier combo (e.g. Ctrl+S, Return) in the background.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "string" },
                    "combo": { "type": "string" }
                }
            }),
            &["window", "combo"],
        ),
    ]
}

fn tool_spec(name: &str, description: &str, mut schema: Value, required: &[&str]) -> Value {
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema
    })
}

fn handle_tool_call<B: AgentBackend>(session: &mut AgentSession<B>, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or("");
    let args = &params["arguments"];
    match name {
        "list_windows" => text_or_err(session.list_windows().map(|w| json_pretty(&w))),
        "agent_status" => text_or_err(session.backend.status().map(|s| json_pretty(&s))),
        "get_window_state" => call_get_state(session, args),
        "click" => call_click(session, args),
        "type_text" => call_type_text(session, args),
        "press_key" => call_press_key(session, args),
        "hover" => call_hover(session, args),
        "scroll" => call_scroll(session, args),
        "drag" => call_drag(session, args),
        other => tool_error(format!("unknown tool: {other}")),
    }
}

fn call_get_state<B: AgentBackend>(session: &mut AgentSession<B>, args: &Value) -> Value {
    let Some(window) = args["window"].as_str() else {
        return tool_error("missing required 'window'");
    };
    let screenshot = args["screenshot"].as_bool().unwrap_or(true);
    let popups = args["include_popups"].as_bool().unwrap_or(false);
    let depth = args["max_depth"].as_u64().and_then(|v| usize::try_from(v).ok());
    let view = match session.get_window_state(window, screenshot, popups, depth) {
        Ok(v) => v,
        Err(err) => return tool_error(err.to_string()),
    };
    let mut content = vec![json!({ "type": "text", "text": view.outline })];
    if let Some(shot) = view.screenshot {
        content.push(json!({
            "type": "image",
            "data": shot.png_base64,
            "mimeType": "image/png"
        }));
    }
    json!({ "content": content, "isError": false })
}

fn call_click<B: AgentBackend>(session: &mut AgentSession<B>, args: &Value) -> Value {
    let Some(window) = args["window"].as_str() else {
        return tool_error("missing required 'window'");
    };
    let coords = args["x"].as_f64().zip(args["y"].as_f64());
    let space = match parse_coord_space(args) {
        Ok(s) => s,
        Err(err) => return tool_error(err),
    };
    let button = match parse_button(args["button"].as_str()) {
        Ok(b) => b,
        Err(err) => return tool_error(err),
    };
    let count = args["count"].as_u64().unwrap_or(1).clamp(1, 3) as u8;
    outcome_reply(&session.click(window, args["ref_id"].as_str(), coords, space, button, count))
}

fn call_type_text<B: AgentBackend>(session: &mut AgentSession<B>, args: &Value) -> Value {
    let (Some(window), Some(text)) = (args["window"].as_str(), args["text"].as_str()) else {
        return tool_error("missing required 'window' or 'text'");
    };
    let replace = args["replace"].as_bool().unwrap_or(false);
    let submit = args["submit"].as_bool().unwrap_or(false);
    outcome_reply(&session.type_text(window, text, args["ref_id"].as_str(), replace, submit))
}

fn call_press_key<B: AgentBackend>(session: &mut AgentSession<B>, args: &Value) -> Value {
    let (Some(window), Some(combo)) = (args["window"].as_str(), args["combo"].as_str()) else {
        return tool_error("missing required 'window' or 'combo'");
    };
    outcome_reply(&session.press_key(window, combo))
}

fn call_hover<B: AgentBackend>(session: &mut AgentSession<B>, args: &Value) -> Value {
    let Some(window) = args["window"].as_str() else {
        return tool_error("missing required 'window'");
    };
    let space = match parse_coord_space(args) {
        Ok(s) => s,
        Err(err) => return tool_error(err),
    };
    let coords = args["x"].as_f64().zip(args["y"].as_f64());
    let hold = args["hold_hover"].as_bool().unwrap_or(false);
    outcome_reply(&session.hover(window, args["ref_id"].as_str(), coords, space, hold))
}

fn call_scroll<B: AgentBackend>(session: &mut AgentSession<B>, args: &Value) -> Value {
    let Some(window) = args["window"].as_str() else {
        return tool_error("missing required 'window'");
    };
    let space = match parse_coord_space(args) {
        Ok(s) => s,
        Err(err) => return tool_error(err),
    };
    let coords = args["x"].as_f64().zip(args["y"].as_f64());
    let dx = args["dx"].as_f64().unwrap_or(0.0);
    let dy = args["dy"].as_f64().unwrap_or(-3.0);
    outcome_reply(&session.scroll(window, args["ref_id"].as_str(), coords, space, dx, dy))
}

fn call_drag<B: AgentBackend>(session: &mut AgentSession<B>, args: &Value) -> Value {
    let (Some(window), Some(fx), Some(fy), Some(tx), Some(ty)) = (
        args["window"].as_str(),
        args["from_x"].as_f64(),
        args["from_y"].as_f64(),
        args["to_x"].as_f64(),
        args["to_y"].as_f64(),
    ) else {
        return tool_error("missing required window/from_x/from_y/to_x/to_y");
    };
    let space = match parse_coord_space(args) {
        Ok(s) => s,
        Err(err) => return tool_error(err),
    };
    let button = match parse_button(args["button"].as_str()) {
        Ok(b) => b,
        Err(err) => return tool_error(err),
    };
    let steps = args["steps"].as_u64().unwrap_or(8).clamp(1, 32) as u8;
    outcome_reply(&session.drag(window, (fx, fy), (tx, ty), space, button, steps))
}

fn parse_coord_space(args: &Value) -> Result<CoordSpace, String> {
    args["coord_space"]
        .as_str()
        .map_or(Ok(CoordSpace::Logical), |raw| CoordSpace::parse(raw).map_err(|e| e.message))
}

pub fn parse_button(raw: Option<&str>) -> Result<MouseButton, String> {
    match raw.unwrap_or("left").trim().to_lowercase().as_str() {
        "" | "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        other => Err(format!("unknown mouse button {other:?}")),
    }
}

fn text_or_err<E: std::fmt::Display>(result: Result<String, E>) -> Value {
    match result {
        Ok(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": false }),
        Err(err) => tool_error(err.to_string()),
    }
}

fn outcome_reply(outcome: &ActionOutcome) -> Value {
    json!({
        "content": [{ "type": "text", "text": json_pretty(outcome) }],
        "isError": !outcome.ok
    })
}

fn tool_error(message: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": message.into() }],
        "isError": true
    })
}

fn json_pretty<T: Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ladder::tests::MockBackend;

    #[test]
    fn mcp_handles_initialize_notification_list_and_tool_calls() {
        let mut session = AgentSession::new(MockBackend::with_window());
        let init = handle_line(&mut session, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#).unwrap();
        assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSION);

        assert!(handle_line(&mut session, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());

        let tools = handle_line(&mut session, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
        let list = tools["result"]["tools"].as_array().unwrap();
        assert!(list.iter().any(|t| t["name"] == "get_window_state"));
        assert!(list.iter().any(|t| t["name"] == "click"));

        let state = handle_line(
            &mut session,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_window_state","arguments":{"window":"notes"}}}"#,
        )
        .unwrap();
        let content = state["result"]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["mimeType"], "image/png");
    }
}
