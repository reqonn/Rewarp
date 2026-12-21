//! Shows on Discord what is being clipped, over the pipe Discord listens on.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Kinds of messages: the greeting, and everything after it.
const HELLO: u32 = 0;
const MESSAGE: u32 = 1;

/// Discord fetches the picture itself.
const LOGO: &str = "https://raw.githubusercontent.com/reqonn/Rewarp/main/assets/icon.png";

/// The two buttons under the status. Discord shows them to others, not to
/// the one whose status it is.
const BUTTONS: [(&str, &str); 2] =
    [("Download Rewarp", "https://github.com/reqonn/Rewarp/releases/latest"), ("Website", "https://rewarp.app")];

/// What others see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub title: String,
    pub details: String,
    pub state: &'static str,
    /// Since when, in unix seconds.
    pub since: i64,
}

impl Activity {
    pub fn of(game: Option<&str>, replay_on: bool, since: i64) -> Self {
        let state = if replay_on { "Instant replay on" } else { "Instant replay paused" };
        let (title, details) = match game {
            Some("Desktop") | None => ("Rewarp".to_owned(), "Ready to clip".to_owned()),
            Some(game) => (format!("{game} with Rewarp"), format!("Clipping {game}")),
        };
        Self { title, details, state, since }
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.title,
            "details": self.details,
            "state": self.state,
            "status_display_type": 0,
            "timestamps": { "start": self.since },
            "assets": { "large_image": LOGO, "large_text": "Rewarp · free game clipper" },
            "buttons": BUTTONS.map(|(label, url)| json!({ "label": label, "url": url })),
        })
    }
}

#[derive(Default)]
pub struct DiscordRpcClient {
    /// The open pipe and the app it was opened for.
    pipe: Option<(File, String)>,
    sent: u64,
}

impl DiscordRpcClient {
    pub fn is_connected_to(&self, app_id: &str) -> bool {
        self.pipe.as_ref().is_some_and(|(_, id)| id == app_id)
    }

    /// Connects to the first Discord that answers.
    fn connect(&mut self, app_id: &str) -> bool {
        if self.is_connected_to(app_id) {
            return true;
        }
        let hello = json!({ "v": 1, "client_id": app_id });
        self.pipe = (0..10).find_map(|n| {
            let mut pipe = OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")).ok()?;
            write_frame(&mut pipe, HELLO, &hello).ok()?;
            matches!(read_frame(&mut pipe), Some((MESSAGE, _))).then(|| (pipe, app_id.to_owned()))
        });
        self.pipe.is_some()
    }

    /// Shows `activity`. False when that did not work; the next call connects
    /// anew.
    pub fn show(&mut self, app_id: &str, activity: &Activity) -> bool {
        self.connect(app_id) && self.send(Some(activity))
    }

    /// Shows nothing any more and hangs up.
    pub fn clear(&mut self) {
        if self.pipe.is_some() {
            self.send(None);
            self.pipe = None;
        }
    }

    fn send(&mut self, activity: Option<&Activity>) -> bool {
        self.sent += 1;
        let mut args = json!({ "pid": std::process::id() });
        if let Some(activity) = activity {
            args["activity"] = activity.to_json();
        }
        let message = json!({ "cmd": "SET_ACTIVITY", "args": args, "nonce": format!("rewarp-{}", self.sent) });
        let answer = self.pipe.as_mut().and_then(|(pipe, _)| {
            write_frame(pipe, MESSAGE, &message).ok()?;
            read_frame(pipe)
        });
        let accepted = matches!(&answer, Some((MESSAGE, a)) if a["evt"] != "ERROR");
        if !accepted {
            if let Some((kind, answer)) = answer {
                crate::log::warn("discord", &format!("not accepted ({kind}): {answer}"));
            }
            self.pipe = None;
        }
        accepted
    }
}

/// One message: its kind, its length, then JSON.
fn frame(kind: u32, message: &Value) -> Vec<u8> {
    let text = message.to_string();
    [&kind.to_le_bytes()[..], &(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()
}

fn write_frame(pipe: &mut File, kind: u32, message: &Value) -> std::io::Result<()> {
    pipe.write_all(&frame(kind, message))
}

fn read_frame(pipe: &mut File) -> Option<(u32, Value)> {
    let mut head = [[0_u8; 4]; 2];
    wait_for(pipe, 8)?;
    pipe.read_exact(head.as_flattened_mut()).ok()?;
    let [kind, len] = head.map(u32::from_le_bytes);
    if len > 256 * 1024 {
        return None;
    }
    let mut text = vec![0_u8; len as usize];
    wait_for(pipe, len)?;
    pipe.read_exact(&mut text).ok()?;
    Some((kind, serde_json::from_slice(&text).ok()?))
}

/// Waits until `bytes` can be read, a moment at most: reading would otherwise
/// hang for as long as Discord says nothing.
fn wait_for(pipe: &File, bytes: u32) -> Option<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::PeekNamedPipe;
    let end = Instant::now() + Duration::from_millis(1500);
    loop {
        let mut there = 0_u32;
        unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle()), None, 0, None, Some(&mut there), None) }.ok()?;
        if there >= bytes {
            return Some(());
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_clipped() {
        let a = Activity::of(Some("Valorant"), true, 5);
        assert_eq!((a.title.as_str(), a.details.as_str(), a.state), ("Valorant with Rewarp", "Clipping Valorant", "Instant replay on"));
        assert_eq!(Activity::of(None, false, 5).state, "Instant replay paused");
        assert_eq!(Activity::of(Some("Desktop"), true, 5).details, "Ready to clip");
        let buttons = a.to_json()["buttons"].clone();
        assert_eq!(buttons.as_array().map(Vec::len), Some(2));
        assert!(BUTTONS.iter().all(|(label, url)| label.len() <= 32 && url.starts_with("https://")));
        assert_eq!(a.to_json()["timestamps"]["start"], 5);
        assert_eq!(frame(1, &json!({})), [1, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
    }

    /// Live check against a running Discord: connects and greets only (nothing
    /// shows on the profile).
    /// `cargo test --lib discord_rpc -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_handshake() {
        assert!(DiscordRpcClient::default().connect(crate::config::DEFAULT_DISCORD_APP_ID));
    }
}
