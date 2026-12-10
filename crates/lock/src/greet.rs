//! The login window's side of things: who may log in, whose sessions run already, and
//! greetd, which checks the password and starts the session once the window has gone.

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

use crate::pam::Failure;

/// What greetd runs as the person once they are in, and what it is told it is.
pub const SESSION: &[&str] = &["nekoland-session"];
const SESSION_ENV: &[&str] = &[
    "XDG_SESSION_TYPE=wayland",
    "XDG_SESSION_DESKTOP=nekoland",
    "XDG_CURRENT_DESKTOP=Nekoland",
];

/// Someone who may log in.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub login: String,
    /// The full name, where the account has one; else the login.
    pub name: String,
    pub uid: u32,
    pub home: PathBuf,
}

/// The people who log in on this computer: accounts in login.defs' range of user IDs with
/// a shell that logs in, as GDM and macOS's login window list them.
pub fn people() -> Vec<Person> {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    people_in(&read("/etc/passwd"), uid_range(&read("/etc/login.defs")))
}

/// UID_MIN and UID_MAX, or Debian's defaults.
fn uid_range(defs: &str) -> (u32, u32) {
    let value = |key: &str| {
        defs.lines()
            .filter_map(|line| line.split_once(char::is_whitespace))
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value.trim().parse().ok())
    };
    (value("UID_MIN").unwrap_or(1000), value("UID_MAX").unwrap_or(60000))
}

fn people_in(passwd: &str, (min, max): (u32, u32)) -> Vec<Person> {
    passwd
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let [login, _, uid, _, gecos, home, shell] = fields[..] else { return None };
            let uid: u32 = uid.parse().ok()?;
            let logs_in = !["nologin", "false"].iter().any(|end| shell.ends_with(end));
            ((min..=max).contains(&uid) && logs_in && !login.is_empty()).then(|| {
                let full = gecos.split(',').next().unwrap_or_default().trim();
                Person {
                    login: login.to_string(),
                    name: if full.is_empty() { login.to_string() } else { full.to_string() },
                    uid,
                    home: PathBuf::from(home),
                }
            })
        })
        .collect()
}

/// The person's picture: the one AccountsService keeps, which the login window may read,
/// or ~/.face where the home folder lets it be read.
pub fn picture_file(person: &Person) -> Option<PathBuf> {
    [Path::new("/var/lib/AccountsService/icons").join(&person.login), person.home.join(".face")]
        .into_iter()
        .find(|path| std::fs::File::open(path).is_ok())
}

const LOGIND: &str = "org.freedesktop.login1";

/// The sessions people are logged in to at this seat, by user ID: the session to switch
/// to, for each.
pub fn sessions() -> zbus::Result<Vec<(u32, String)>> {
    let bus = zbus::blocking::Connection::system()?;
    let manager = zbus::blocking::Proxy::new(&bus, LOGIND, "/org/freedesktop/login1", "org.freedesktop.login1.Manager")?;
    let listed: Vec<(String, u32, String, String, zbus::zvariant::OwnedObjectPath)> = manager.call("ListSessions", &())?;
    let mut found = Vec::new();
    for (id, uid, _, seat, path) in listed {
        if seat != "seat0" {
            continue;
        }
        let session = zbus::blocking::Proxy::new(&bus, LOGIND, path, "org.freedesktop.login1.Session")?;
        let class: String = session.get_property("Class")?;
        let state: String = session.get_property("State")?;
        let remote: bool = session.get_property("Remote")?;
        if class == "user" && state != "closing" && !remote {
            found.push((uid, id));
        }
    }
    Ok(found)
}

/// Switches the seat to session `id`, which shows that person's own lock.
pub fn switch_to(id: &str) -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::system()?;
    let manager = zbus::blocking::Proxy::new(&bus, LOGIND, "/org/freedesktop/login1", "org.freedesktop.login1.Manager")?;
    manager.call("ActivateSession", &(id,))
}

/// What greetd said.
#[derive(Debug, PartialEq)]
enum Answer {
    Done,
    /// A question: the password when `secret`.
    Asks { secret: bool, message: String },
    /// Something only to be read, as that the password has expired.
    Says(String),
    /// The password was not right.
    Wrong,
    Failed(String),
}

fn answer_of(reply: &Value) -> Answer {
    let text = |key: &str| reply.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    match reply.get("type").and_then(Value::as_str) {
        Some("success") => Answer::Done,
        Some("auth_message") => match reply.get("auth_message_type").and_then(Value::as_str) {
            Some("secret") => Answer::Asks { secret: true, message: text("auth_message") },
            Some("visible") => Answer::Asks { secret: false, message: text("auth_message") },
            _ => Answer::Says(text("auth_message")),
        },
        Some("error") if reply.get("error_type").and_then(Value::as_str) == Some("auth_error") => Answer::Wrong,
        _ => Answer::Failed(text("description")),
    }
}

/// greetd's socket, which it names in the greeter's environment.
struct Greetd(UnixStream);

impl Greetd {
    fn connect() -> std::io::Result<Self> {
        let path = std::env::var_os("GREETD_SOCK")
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "GREETD_SOCK is not set"))?;
        Ok(Self(UnixStream::connect(path)?))
    }

    /// One request and its reply, each a length in the machine's byte order and JSON.
    fn ask(&mut self, request: &Value) -> std::io::Result<Answer> {
        let body = request.to_string();
        let length = u32::try_from(body.len()).map_err(|_| std::io::Error::other("request too long"))?;
        self.0.write_all(&length.to_ne_bytes())?;
        self.0.write_all(body.as_bytes())?;
        let mut length = [0; 4];
        self.0.read_exact(&mut length)?;
        let mut body = vec![0; u32::from_ne_bytes(length) as usize];
        self.0.read_exact(&mut body)?;
        let reply: Value = serde_json::from_slice(&body).map_err(std::io::Error::other)?;
        Ok(answer_of(&reply))
    }
}

/// Logs `login` in with `password` through greetd, and has it start Nekoland for them once
/// the login window is gone. Blocks for as long as PAM takes.
pub fn log_in(login: &str, password: &str) -> Result<(), Failure> {
    let unable = |err: std::io::Error| Failure::Unable(format!("greetd: {err}"));
    let mut greetd = Greetd::connect().map_err(unable)?;
    let outcome = converse(&mut greetd, login, password);
    if outcome.is_err() {
        // A session left half made keeps greetd from making the next.
        let _ = greetd.ask(&json!({"type": "cancel_session"}));
    }
    outcome
}

fn converse(greetd: &mut Greetd, login: &str, password: &str) -> Result<(), Failure> {
    let unable = |err: std::io::Error| Failure::Unable(format!("greetd: {err}"));
    let mut answer = greetd.ask(&json!({"type": "create_session", "username": login})).map_err(unable)?;
    let mut given = false;
    loop {
        answer = match answer {
            Answer::Done => break,
            Answer::Asks { secret: true, .. } if !given => {
                given = true;
                greetd.ask(&json!({"type": "post_auth_message_response", "response": password})).map_err(unable)?
            }
            // shortcut: a second question, as a one-time code is, is not asked of the person;
            // ask it in the field once PAM is set up for such codes.
            Answer::Asks { message, .. } => return Err(Failure::Unable(format!("PAM asks more: {message}"))),
            Answer::Says(_) => greetd.ask(&json!({"type": "post_auth_message_response"})).map_err(unable)?,
            Answer::Wrong => return Err(Failure::Wrong),
            Answer::Failed(why) => return Err(Failure::Unable(why)),
        };
    }
    match greetd.ask(&json!({"type": "start_session", "cmd": SESSION, "env": SESSION_ENV})).map_err(unable)? {
        Answer::Done => Ok(()),
        Answer::Wrong => Err(Failure::Wrong),
        other => Err(Failure::Unable(format!("{other:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_who_log_in_are_listed() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                      _greetd:x:998:998::/var/lib/greetd:/usr/sbin/nologin\n\
                      alice:x:1000:1000:Alice Chen,,,:/home/alice:/bin/bash\n\
                      bob:x:1001:1001::/home/bob:/usr/bin/zsh\n\
                      gone:x:1002:1002:Gone:/home/gone:/bin/false\n\
                      nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n";
        let people = people_in(passwd, uid_range("UID_MIN\t\t\t 1000\nUID_MAX\t\t\t60000\n"));
        let names: Vec<(&str, &str)> = people.iter().map(|p| (p.login.as_str(), p.name.as_str())).collect();
        assert_eq!(names, [("alice", "Alice Chen"), ("bob", "bob")]);
        assert_eq!(uid_range(""), (1000, 60000));
    }

    #[test]
    fn greetd_replies_are_read() {
        let reply = |text: &str| answer_of(&serde_json::from_str(text).unwrap());
        assert_eq!(reply(r#"{"type":"success"}"#), Answer::Done);
        assert_eq!(
            reply(r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#),
            Answer::Asks { secret: true, message: "Password: ".into() }
        );
        assert_eq!(reply(r#"{"type":"auth_message","auth_message_type":"info","auth_message":"hi"}"#), Answer::Says("hi".into()));
        assert_eq!(reply(r#"{"type":"error","error_type":"auth_error","description":"x"}"#), Answer::Wrong);
        assert_eq!(reply(r#"{"type":"error","error_type":"error","description":"no"}"#), Answer::Failed("no".into()));
    }
}
