//! CLI and stdio MCP entrypoint (`nekoland-agent`) for driving Nekoland windows in the background.

mod client;
mod ladder;
mod mcp;

use std::path::PathBuf;

use base64::{engine::general_purpose::STANDARD, Engine};
use common::agent::MouseButton;

use crate::{
    client::ClientError,
    ladder::{AgentBackend, AgentSession, CoordSpace, LiveBackend},
};

#[derive(Clone, Debug, PartialEq)]
enum Command {
    Help,
    Mcp,
    Interactive,
    Windows,
    Status,
    Pause,
    Resume,
    Stop,
    State {
        window: String,
        no_screenshot: bool,
        include_popups: bool,
    },
    Screenshot {
        window: String,
        out: Option<PathBuf>,
        include_popups: bool,
    },
    Click {
        window: String,
        ref_id: Option<String>,
        coords: Option<(f64, f64)>,
        space: CoordSpace,
        button: MouseButton,
        count: u8,
    },
    Hover {
        window: String,
        ref_id: Option<String>,
        coords: Option<(f64, f64)>,
        space: CoordSpace,
        hold: bool,
    },
    Drag {
        window: String,
        from: (f64, f64),
        to: (f64, f64),
        space: CoordSpace,
    },
    Scroll {
        window: String,
        dx: f64,
        dy: f64,
        coords: Option<(f64, f64)>,
        space: CoordSpace,
    },
    Type {
        window: String,
        text: String,
        ref_id: Option<String>,
        replace: bool,
        submit: bool,
    },
    Key {
        window: String,
        combo: String,
    },
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse_args(&args) {
        Ok(cmd) => cmd,
        Err(msg) => {
            eprintln!("error: {msg}");
            print_help();
            std::process::exit(2);
        }
    };
    if matches!(cmd, Command::Help) {
        print_help();
        return;
    }
    let mut session = AgentSession::new(LiveBackend::default());
    if let Err(err) = run_command(&mut session, cmd) {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

fn interactive<B: AgentBackend>(session: &mut AgentSession<B>) -> Result<(), ClientError> {
    use std::io::BufRead;
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| ClientError::io(e.to_string()))?;
        if line.trim() == "quit" {
            break;
        }
        let args = if line.starts_with('[') {
            serde_json::from_str::<Vec<String>>(&line).map_err(|e| e.to_string())
        } else {
            Ok(line.split_whitespace().map(str::to_owned).collect())
        };
        match args.and_then(|a| parse_args(&a)) {
            Ok(Command::Interactive | Command::Mcp) => eprintln!("already interactive"),
            Ok(cmd) => {
                if let Err(e) = run_command(session, cmd) {
                    eprintln!("{e}");
                }
            }
            Err(e) => eprintln!("{e}"),
        }
    }
    Ok(())
}

fn run_command<B: AgentBackend>(session: &mut AgentSession<B>, cmd: Command) -> Result<(), ClientError> {
    match cmd {
        Command::Help => Ok(()),
        Command::Interactive => interactive(session),
        Command::Mcp => {
            let stdin = std::io::stdin().lock();
            let stdout = std::io::stdout().lock();
            mcp::run_stdio(session, stdin, stdout).map_err(|err| ClientError::io(err.to_string()))
        }
        Command::Windows => print_json(&session.list_windows()?),
        Command::Status => print_json(&session.backend.status()?),
        Command::Pause => {
            session.backend.pause()?;
            println!("paused");
            Ok(())
        }
        Command::Resume => {
            session.backend.resume()?;
            println!("resumed");
            Ok(())
        }
        Command::Stop => {
            session.backend.stop()?;
            println!("stopped");
            Ok(())
        }
        Command::State {
            window,
            no_screenshot,
            include_popups,
        } => {
            let view =
                session.get_window_state(&window, no_screenshot.then_some(false), include_popups, None)?;
            print!("{}", view.outline);
            if let Some(shot) = view.screenshot {
                println!(
                    "screenshot={}x{} (scale {})",
                    shot.pixel_width, shot.pixel_height, shot.scale
                );
            }
            Ok(())
        }
        Command::Screenshot {
            window,
            out,
            include_popups,
        } => {
            let win = session.resolve_window(&window)?;
            let shot = session.backend.screenshot(&win.id, include_popups)?;
            if let Some(path) = out {
                let bytes = STANDARD
                    .decode(&shot.png_base64)
                    .map_err(|err| ClientError::io(format!("decode png: {err}")))?;
                std::fs::write(&path, bytes)
                    .map_err(|err| ClientError::io(format!("write {}: {err}", path.display())))?;
                println!("{} ({}x{})", path.display(), shot.pixel_width, shot.pixel_height);
            } else {
                print_json(&shot)?;
            }
            Ok(())
        }
        Command::Click {
            window,
            ref_id,
            coords,
            space,
            button,
            count,
        } => finish_outcome(&session.click(&window, ref_id.as_deref(), coords, space, button, count)),
        Command::Hover {
            window,
            ref_id,
            coords,
            space,
            hold,
        } => finish_outcome(&session.hover(&window, ref_id.as_deref(), coords, space, hold)),
        Command::Drag {
            window,
            from,
            to,
            space,
        } => finish_outcome(&session.drag(&window, from, to, space, MouseButton::Left, 8)),
        Command::Scroll {
            window,
            dx,
            dy,
            coords,
            space,
        } => finish_outcome(&session.scroll(&window, None, coords, space, dx, dy)),
        Command::Type {
            window,
            text,
            ref_id,
            replace,
            submit,
        } => finish_outcome(&session.type_text(&window, &text, ref_id.as_deref(), replace, submit)),
        Command::Key { window, combo } => finish_outcome(&session.press_key(&window, &combo)),
    }
}

fn finish_outcome(outcome: &ladder::ActionOutcome) -> Result<(), ClientError> {
    print_json(outcome)?;
    if outcome.ok {
        Ok(())
    } else {
        Err(ClientError::protocol(
            outcome.code,
            outcome.error.as_deref().unwrap_or("action failed"),
        ))
    }
}

fn print_json<T: serde::Serialize>(val: &T) -> Result<(), ClientError> {
    let text = serde_json::to_string_pretty(val).map_err(|err| ClientError::io(err.to_string()))?;
    println!("{text}");
    Ok(())
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    let Some((sub, rest)) = args.split_first() else {
        return Ok(Command::Help);
    };
    match sub.as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "interactive" => Ok(Command::Interactive),
        "mcp" => Ok(Command::Mcp),
        "windows" => Ok(Command::Windows),
        "status" => Ok(Command::Status),
        "pause" => Ok(Command::Pause),
        "resume" => Ok(Command::Resume),
        "stop" => Ok(Command::Stop),
        "state" => parse_state(rest),
        "screenshot" => parse_screenshot(rest),
        "click" => parse_click(rest, MouseButton::Left, 1),
        "double-click" => parse_click(rest, MouseButton::Left, 2),
        "right-click" => parse_click(rest, MouseButton::Right, 1),
        "hover" => parse_hover(rest),
        "drag" => parse_drag(rest),
        "scroll" => parse_scroll(rest),
        "type" => parse_type(rest),
        "key" => parse_key(rest),
        other => Err(format!("unknown subcommand {other:?}")),
    }
}

fn parse_state(args: &[String]) -> Result<Command, String> {
    let (positional, flags) = split_flags(args)?;
    let window = req_pos(&positional, 0, "state <window>")?;
    Ok(Command::State {
        window,
        no_screenshot: flags.has("no-screenshot"),
        include_popups: flags.has("popups"),
    })
}

fn parse_screenshot(args: &[String]) -> Result<Command, String> {
    let (positional, flags) = split_flags(args)?;
    let window = req_pos(&positional, 0, "screenshot <window>")?;
    Ok(Command::Screenshot {
        window,
        out: flags.get("out").map(PathBuf::from),
        include_popups: flags.has("popups"),
    })
}

fn parse_click(args: &[String], button: MouseButton, count: u8) -> Result<Command, String> {
    let (positional, flags) = split_flags(args)?;
    let window = req_pos(&positional, 0, "click <window> [<x> <y>]")?;
    let ref_id = flags.get("ref").map(str::to_string);
    let coords = opt_point(&positional, 1)?;
    let space = coord_space_flag(&flags)?;
    let btn = match flags.get("button") {
        Some(raw) => mcp::parse_button(Some(raw))?,
        None => button,
    };
    Ok(Command::Click {
        window,
        ref_id,
        coords,
        space,
        button: btn,
        count,
    })
}

fn parse_hover(args: &[String]) -> Result<Command, String> {
    let (positional, flags) = split_flags(args)?;
    let window = req_pos(&positional, 0, "hover <window> [<x> <y>]")?;
    Ok(Command::Hover {
        window,
        ref_id: flags.get("ref").map(str::to_string),
        coords: opt_point(&positional, 1)?,
        space: coord_space_flag(&flags)?,
        hold: flags.has("hold"),
    })
}

fn parse_drag(args: &[String]) -> Result<Command, String> {
    let (positional, flags) = split_flags(args)?;
    let window = req_pos(&positional, 0, "drag <window> <x1> <y1> <x2> <y2>")?;
    let fx = parse_num(positional.get(1), "from_x")?;
    let fy = parse_num(positional.get(2), "from_y")?;
    let tx = parse_num(positional.get(3), "to_x")?;
    let ty = parse_num(positional.get(4), "to_y")?;
    Ok(Command::Drag {
        window,
        from: (fx, fy),
        to: (tx, ty),
        space: coord_space_flag(&flags)?,
    })
}

fn parse_scroll(args: &[String]) -> Result<Command, String> {
    let (positional, flags) = split_flags(args)?;
    let window = req_pos(&positional, 0, "scroll <window> <dx> <dy>")?;
    let dx = parse_num(positional.get(1), "dx")?;
    let dy = parse_num(positional.get(2), "dy")?;
    let coords = opt_point(&positional, 3)?;
    Ok(Command::Scroll {
        window,
        dx,
        dy,
        coords,
        space: coord_space_flag(&flags)?,
    })
}

fn parse_type(args: &[String]) -> Result<Command, String> {
    let (positional, flags) = split_flags(args)?;
    let window = req_pos(&positional, 0, "type <window> <text>")?;
    let text = req_pos(&positional, 1, "type <window> <text>")?;
    Ok(Command::Type {
        window,
        text,
        ref_id: flags.get("ref").map(str::to_string),
        replace: flags.has("replace"),
        submit: flags.has("submit"),
    })
}

fn parse_key(args: &[String]) -> Result<Command, String> {
    let (positional, _) = split_flags(args)?;
    Ok(Command::Key {
        window: req_pos(&positional, 0, "key <window> <combo>")?,
        combo: req_pos(&positional, 1, "key <window> <combo>")?,
    })
}

struct Flags(std::collections::HashMap<String, Option<String>>);

impl Flags {
    fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|v| v.as_deref())
    }
}

fn split_flags(args: &[String]) -> Result<(Vec<String>, Flags), String> {
    let mut positional = Vec::new();
    let mut flags = std::collections::HashMap::new();
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        if let Some(rest) = arg.strip_prefix("--") {
            if let Some((k, v)) = rest.split_once('=') {
                flags.insert(k.to_string(), Some(v.to_string()));
            } else if matches!(rest, "out" | "ref" | "coord-space" | "button") {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| format!("--{rest} requires a value"))?;
                flags.insert(rest.to_string(), Some(val.clone()));
            } else {
                flags.insert(rest.to_string(), None);
            }
        } else {
            positional.push(arg.clone());
        }
        idx += 1;
    }
    Ok((positional, Flags(flags)))
}

fn req_pos(pos: &[String], index: usize, usage: &str) -> Result<String, String> {
    pos.get(index)
        .cloned()
        .ok_or_else(|| format!("missing argument for `{usage}`"))
}

fn parse_num(val: Option<&String>, label: &str) -> Result<f64, String> {
    val.ok_or_else(|| format!("missing {label}"))?
        .parse::<f64>()
        .map_err(|_| format!("invalid number for {label}"))
}

fn opt_point(pos: &[String], start: usize) -> Result<Option<(f64, f64)>, String> {
    match (pos.get(start), pos.get(start + 1)) {
        (Some(xs), Some(ys)) => Ok(Some((parse_num(Some(xs), "x")?, parse_num(Some(ys), "y")?))),
        (Some(_), None) => Err("expected both x and y coordinates".into()),
        _ => Ok(None),
    }
}

fn coord_space_flag(flags: &Flags) -> Result<CoordSpace, String> {
    flags.get("coord-space").map_or(Ok(CoordSpace::Logical), |raw| {
        CoordSpace::parse(raw).map_err(|e| e.message)
    })
}

fn print_help() {
    println!(
        "nekoland-agent — non-focus-stealing background computer use & MCP server\n\n\
         SUBCOMMANDS:\n  \
           interactive                            Keep one session; lines of words or JSON argv arrays, quit to exit\n  \
           mcp                                    Run stdio JSON-RPC 2.0 MCP server\n  \
           windows                                Choose one window and list its grant\n  \
           state <win> [--no-screenshot]          AT-SPI2 outline (+ screenshot)\n  \
           screenshot <win> [--out PATH]\n  \
           click|double-click|right-click <win> [<x> <y>] [--ref ID] [--coord-space logical|screenshot]\n  \
           hover <win> <x> <y> [--hold]\n  \
           drag <win> <x1> <y1> <x2> <y2>\n  \
           scroll <win> <dx> <dy> [<x> <y>]\n  \
           type <win> <text> [--ref ID] [--replace] [--submit]\n  \
           key <win> <combo>\n  \
           status | pause | resume | stop"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_args(items: &[&str]) -> Vec<String> {
        items.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn cli_parser_covers_subcommands_and_flags() {
        assert_eq!(parse_args(&[]).unwrap(), Command::Help);
        assert_eq!(parse_args(&vec_args(&["mcp"])).unwrap(), Command::Mcp);
        assert_eq!(
            parse_args(&vec_args(&["click", "firefox", "--ref", "e4"])).unwrap(),
            Command::Click {
                window: "firefox".into(),
                ref_id: Some("e4".into()),
                coords: None,
                space: CoordSpace::Logical,
                button: MouseButton::Left,
                count: 1,
            }
        );
        assert_eq!(
            parse_args(&vec_args(&["type", "foot", "你好", "--submit", "--replace"])).unwrap(),
            Command::Type {
                window: "foot".into(),
                text: "你好".into(),
                ref_id: None,
                replace: true,
                submit: true,
            }
        );
        assert!(parse_args(&vec_args(&["click", "foot", "10"])).is_err());
    }
}
