//! Shared JSON wire protocol between the compositor and `nekoland-agent`.

use serde::{Deserialize, Serialize};

/// A v2 connection owns a single window grant. No transferable bearer token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rights {
    pub inspect: bool,
    pub invoke: bool,
    pub edit: bool,
    pub capture: bool,
    pub input: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RequestFrame {
    pub request_id: u64,
    #[serde(flatten)]
    pub request: AgentRequest,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ReplyFrame {
    pub request_id: u64,
    #[serde(flatten)]
    pub response: AgentResponse,
}

/// Environment variable set by the compositor to its background-agent control socket.
pub const AGENT_SOCKET_ENV: &str = "NEKOLAND_AGENT_SOCKET";
pub const AGENT_SOCKET_PREFIX: &str = "nekoland-agent-";
pub const AGENT_SOCKET_SUFFIX: &str = ".v2.sock";
pub const MAX_CLICK_COUNT: u8 = 3;
pub const MAX_DRAG_STEPS: u8 = 32;

const fn default_click_count() -> u8 {
    1
}

const fn default_drag_steps() -> u8 {
    8
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl MouseButton {
    /// Linux `evdev` button code (`BTN_LEFT`, `BTN_RIGHT`, `BTN_MIDDLE`).
    pub const fn evdev_code(self) -> u32 {
        match self {
            Self::Left => 0x110,
            Self::Right => 0x111,
            Self::Middle => 0x112,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Locked,
    Paused,
    Denied,
    HumanBusy,
    WindowNotFound,
    InvalidRequest,
    CaptureFailed,
    Revoked,
    StaleRef,
    Sensitive,
    AmbiguousTarget,
    Unsupported,
    Unavailable,
    OutcomeUnknown,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AgentRequest {
    Hello {
        version: u8,
    },
    Inspect {
        window_id: String,
        max_depth: usize,
    },
    Invoke {
        window_id: String,
        ref_id: String,
    },
    Edit {
        window_id: String,
        ref_id: String,
        text: String,
        replace: bool,
        submit: bool,
    },
    ListWindows,
    Status,
    Pause,
    Resume,
    Stop,
    Screenshot {
        window_id: String,
        #[serde(default)]
        include_popups: bool,
    },
    PointerMove {
        window_id: String,
        x: f64,
        y: f64,
        #[serde(default)]
        hold_hover: bool,
    },
    PointerClick {
        window_id: String,
        x: f64,
        y: f64,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "default_click_count")]
        count: u8,
    },
    PointerDrag {
        window_id: String,
        from_x: f64,
        from_y: f64,
        to_x: f64,
        to_y: f64,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "default_drag_steps")]
        steps: u8,
    },
    PointerScroll {
        window_id: String,
        x: f64,
        y: f64,
        #[serde(default)]
        dx: f64,
        #[serde(default)]
        dy: f64,
    },
    KeyPress {
        window_id: String,
        combo: String,
    },
    TypeText {
        window_id: String,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowInfo {
    #[serde(default)]
    pub rights: Rights,
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub pid: Option<i32>,
    pub backend: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub workspace: usize,
    pub active_workspace: bool,
    pub focused_by_human: bool,
    pub minimized: bool,
    pub occluded: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenshotResult {
    pub window_id: String,
    pub width: i32,
    pub height: i32,
    pub pixel_width: i32,
    pub pixel_height: i32,
    pub scale: f64,
    pub png_base64: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    pub paused: bool,
    pub locked: bool,
    pub active_sessions: usize,
    pub active_window_id: Option<String>,
    pub active_window_title: Option<String>,
    pub visual_overlay: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentPayload {
    Outline {
        outline: String,
        ref_count: usize,
        truncated: bool,
    },
    Windows {
        windows: Vec<WindowInfo>,
    },
    Status(AgentStatus),
    Screenshot(ScreenshotResult),
    Ack {
        detail: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<AgentPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<ErrorCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl AgentResponse {
    pub fn ok(result: AgentPayload) -> Self {
        Self {
            ok: true,
            result: Some(result),
            code: None,
            error: None,
        }
    }

    pub fn ack(detail: Option<String>) -> Self {
        Self::ok(AgentPayload::Ack { detail })
    }

    pub fn err(code: ErrorCode, error: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            code: Some(code),
            error: Some(error.into()),
        }
    }
}

/// Validates that `x` and `y` are finite numbers suitable for window-local coordinates.
pub fn validate_point(x: f64, y: f64) -> Result<(f64, f64), String> {
    if x.is_finite() && y.is_finite() {
        Ok((x, y))
    } else {
        Err("coordinates must be finite numbers".to_string())
    }
}

/// Clamps click repetition count into `1..=MAX_CLICK_COUNT`.
pub fn clamp_click_count(count: u8) -> u8 {
    count.clamp(1, MAX_CLICK_COUNT)
}

/// Clamps drag interpolation steps into `1..=MAX_DRAG_STEPS`.
pub fn clamp_drag_steps(steps: u8) -> u8 {
    steps.clamp(1, MAX_DRAG_STEPS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_codes_match_linux_evdev() {
        assert_eq!(MouseButton::Left.evdev_code(), 0x110);
        assert_eq!(MouseButton::Right.evdev_code(), 0x111);
        assert_eq!(MouseButton::Middle.evdev_code(), 0x112);
    }

    #[test]
    fn request_deserializes_with_sensible_defaults() {
        let click: AgentRequest =
            serde_json::from_str(r#"{"op":"pointer_click","window_id":"w1","x":12.5,"y":34.0}"#).unwrap();
        assert_eq!(
            click,
            AgentRequest::PointerClick {
                window_id: "w1".into(),
                x: 12.5,
                y: 34.0,
                button: MouseButton::Left,
                count: 1,
            }
        );

        let drag: AgentRequest = serde_json::from_str(
            r#"{"op":"pointer_drag","window_id":"w1","from_x":0,"from_y":0,"to_x":10,"to_y":20}"#,
        )
        .unwrap();
        assert_eq!(
            drag,
            AgentRequest::PointerDrag {
                window_id: "w1".into(),
                from_x: 0.0,
                from_y: 0.0,
                to_x: 10.0,
                to_y: 20.0,
                button: MouseButton::Left,
                steps: 8,
            }
        );
    }

    #[test]
    fn response_roundtrip_preserves_status_and_errors() {
        let ok = AgentResponse::ok(AgentPayload::Status(AgentStatus {
            paused: false,
            locked: false,
            active_sessions: 1,
            active_window_id: Some("id-1".into()),
            active_window_title: Some("Terminal".into()),
            visual_overlay: true,
        }));
        let json = serde_json::to_string(&ok).unwrap();
        assert_eq!(serde_json::from_str::<AgentResponse>(&json).unwrap(), ok);

        let err = AgentResponse::err(ErrorCode::HumanBusy, "human holds pointer grab");
        let err_json = serde_json::to_string(&err).unwrap();
        assert!(!err_json.contains("\"result\""));
        assert_eq!(serde_json::from_str::<AgentResponse>(&err_json).unwrap(), err);
    }

    #[test]
    fn coordinate_and_count_validation_rejects_nan_and_clamps_bounds() {
        assert_eq!(validate_point(10.0, -5.5), Ok((10.0, -5.5)));
        assert!(validate_point(f64::NAN, 0.0).is_err());
        assert!(validate_point(0.0, f64::INFINITY).is_err());
        assert_eq!(clamp_click_count(0), 1);
        assert_eq!(clamp_click_count(99), MAX_CLICK_COUNT);
        assert_eq!(clamp_drag_steps(0), 1);
        assert_eq!(clamp_drag_steps(200), MAX_DRAG_STEPS);
    }
}
