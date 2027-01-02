//! Shows what Rewarp is doing as the user's Discord status, over Discord's
//! local pipe.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows::Win32::System::Pipes::{
    PeekNamedPipe, SetNamedPipeHandleState, PIPE_NOWAIT, PIPE_READMODE_BYTE,
};

const PIPE_PREFIX: &str = r"\\.\pipe\discord-ipc-";
const PIPE_COUNT: u32 = 10;

const KIND_HELLO: u32 = 0;
const KIND_MESSAGE: u32 = 1;

const MAX_WAIT: Duration = Duration::from_millis(1500);
const LOOK_EVERY: Duration = Duration::from_millis(10);
const MAX_ANSWER: usize = 256 * 1024;
/// Discord refuses the whole status if one text is longer.
const MAX_TEXT: usize = 128;

const PICTURE: &str = "https://raw.githubusercontent.com/reqonn/Rewarp/main/assets/icon.png";
const PICTURE_TEXT: &str = "Rewarp · free game clipper";
const BUTTONS: [(&str, &str); 2] = [
    (
        "Download Rewarp",
        "https://github.com/reqonn/Rewarp/releases/latest",
    ),
    ("Website", "https://rewarp.app"),
];

/// What the status says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub title: String,
    pub details: String,
    pub state: &'static str,
    /// Unix seconds; Discord counts up from here.
    pub since: i64,
}

impl Activity {
    pub fn of(game: Option<&str>, replay_on: bool, since: i64) -> Self {
        let game = game
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("desktop"));
        let (title, details) = match game {
            Some(name) => (format!("{name} with Rewarp"), format!("Clipping {name}")),
            None => ("Rewarp".to_owned(), "Ready to clip".to_owned()),
        };
        let state = if replay_on {
            "Instant replay on"
        } else {
            "Instant replay paused"
        };
        Self {
            title,
            details,
            state,
            since,
        }
    }

    fn to_json(&self) -> Value {
        let buttons: Vec<Value> = BUTTONS
            .iter()
            .map(|(label, url)| json!({ "label": label, "url": url }))
            .collect();
        json!({
            "name": shorten(&self.title),
            "details": shorten(&self.details),
            "state": self.state,
            "status_display_type": 0,
            "timestamps": { "start": self.since },
            "assets": { "large_image": PICTURE, "large_text": PICTURE_TEXT },
            "buttons": buttons,
        })
    }
}

/// The connection to Discord, if there is one.
#[derive(Default)]
pub struct DiscordRpcClient {
    link: Option<Link>,
    sent: u64,
}

impl DiscordRpcClient {
    pub fn is_connected_to(&self, app_id: &str) -> bool {
        self.link.as_ref().is_some_and(|link| link.app_id == app_id)
    }

    /// Sets the status, connecting first if needed. True if Discord took it.
    pub fn show(&mut self, app_id: &str, activity: &Activity) -> bool {
        self.show_on(PIPE_PREFIX, app_id, activity)
    }

    /// Removes the status and closes the connection.
    pub fn clear(&mut self) {
        if self.link.is_some() {
            self.set_activity(None);
            self.link = None;
        }
    }

    fn show_on(&mut self, pipe_prefix: &str, app_id: &str, activity: &Activity) -> bool {
        if !self.is_connected_to(app_id) {
            self.link = None;
            self.link = Link::open(pipe_prefix, app_id);
        }
        self.set_activity(Some(activity))
    }

    fn set_activity(&mut self, activity: Option<&Activity>) -> bool {
        let Some(link) = self.link.as_mut() else {
            return false;
        };
        self.sent += 1;
        let mut args = json!({ "pid": std::process::id() });
        if let Some(activity) = activity {
            args["activity"] = activity.to_json();
        }
        let message = json!({
            "cmd": "SET_ACTIVITY",
            "args": args,
            "nonce": format!("rewarp-{}", self.sent),
        });
        let accepted = link
            .ask(KIND_MESSAGE, &message)
            .is_some_and(|answer| answer.accepted());
        if !accepted {
            self.link = None;
        }
        accepted
    }
}

struct Link {
    app_id: String,
    pipe: File,
}

impl Link {
    /// Greets the first Discord that answers. One that refuses the app id ends
    /// the search: the others would refuse it as well.
    fn open(pipe_prefix: &str, app_id: &str) -> Option<Self> {
        for number in 0..PIPE_COUNT {
            let Some(pipe) = open_pipe(&format!("{pipe_prefix}{number}")) else {
                continue;
            };
            let mut link = Self {
                app_id: app_id.to_owned(),
                pipe,
            };
            let hello = json!({ "v": 1, "client_id": app_id });
            if let Some(answer) = link.ask(KIND_HELLO, &hello) {
                return answer.accepted().then_some(link);
            }
        }
        None
    }

    fn ask(&mut self, kind: u32, message: &Value) -> Option<Answer> {
        self.send(&frame(kind, &message.to_string())?)?;
        self.receive()
    }

    /// The pipe does not block, so a full one takes only a part or nothing.
    fn send(&mut self, mut bytes: &[u8]) -> Option<()> {
        let until = Instant::now() + MAX_WAIT;
        while !bytes.is_empty() {
            match self.pipe.write(bytes).ok()? {
                0 if Instant::now() >= until => return None,
                0 => std::thread::sleep(LOOK_EVERY),
                written => bytes = bytes.get(written..)?,
            }
        }
        Some(())
    }

    fn receive(&mut self) -> Option<Answer> {
        let mut head = [0u8; 8];
        self.read_all(&mut head)?;
        let [k0, k1, k2, k3, l0, l1, l2, l3] = head;
        let kind = u32::from_le_bytes([k0, k1, k2, k3]);
        let length = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
        if length > MAX_ANSWER {
            return None;
        }
        let mut body = vec![0u8; length];
        self.read_all(&mut body)?;
        Some(Answer {
            kind,
            text: String::from_utf8_lossy(&body).into_owned(),
        })
    }

    /// Reads in pieces, since an answer may be larger than the pipe's buffer.
    fn read_all(&mut self, into: &mut [u8]) -> Option<()> {
        let until = Instant::now() + MAX_WAIT;
        let mut filled = 0;
        while filled < into.len() {
            if self.waiting_bytes()? == 0 {
                if Instant::now() >= until {
                    return None;
                }
                std::thread::sleep(LOOK_EVERY);
                continue;
            }
            match self.pipe.read(into.get_mut(filled..)?).ok()? {
                0 => return None,
                count => filled += count,
            }
        }
        Some(())
    }

    fn waiting_bytes(&self) -> Option<u32> {
        let mut waiting = 0u32;
        // SAFETY: the handle lives as long as `self.pipe`.
        unsafe { PeekNamedPipe(raw(&self.pipe), None, 0, None, Some(&mut waiting), None) }.ok()?;
        Some(waiting)
    }
}

struct Answer {
    kind: u32,
    text: String,
}

impl Answer {
    fn accepted(&self) -> bool {
        let json = serde_json::from_str::<Value>(&self.text).unwrap_or_default();
        let accepted = self.kind == KIND_MESSAGE && json.is_object() && json["evt"] != "ERROR";
        if !accepted {
            // The rest of it is another one every time.
            let why = json["data"]["message"].as_str().or(json["message"].as_str()).unwrap_or("it does not say why");
            crate::log::warn_once("discord", &format!("the status was refused ({}): {why}", self.kind));
        }
        accepted
    }
}

fn open_pipe(path: &str) -> Option<File> {
    // Whoever owns the pipe may learn who we are, but not act as us.
    let pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
        .open(path)
        .ok()?;
    let mode = PIPE_READMODE_BYTE | PIPE_NOWAIT;
    // SAFETY: valid handle, and `mode` outlives the call.
    unsafe { SetNamedPipeHandleState(raw(&pipe), Some(&mode), None, None) }.ok()?;
    Some(pipe)
}

fn raw(pipe: &File) -> HANDLE {
    HANDLE(pipe.as_raw_handle())
}

fn frame(kind: u32, json: &str) -> Option<Vec<u8>> {
    let length = u32::try_from(json.len()).ok()?;
    let mut bytes = Vec::with_capacity(8 + json.len());
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(json.as_bytes());
    Some(bytes)
}

fn shorten(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE};

    #[test]
    fn texts_name_the_game() {
        let playing = Activity::of(Some("Hades"), true, 7);
        assert_eq!(playing.title, "Hades with Rewarp");
        assert_eq!(playing.details, "Clipping Hades");
        assert_eq!(playing.state, "Instant replay on");
        assert_eq!(playing.since, 7);
        for nothing in [None, Some("Desktop")] {
            let idle = Activity::of(nothing, false, 0);
            assert_eq!(idle.title, "Rewarp");
            assert_eq!(idle.details, "Ready to clip");
            assert_eq!(idle.state, "Instant replay paused");
        }
    }

    #[test]
    fn status_has_two_web_buttons() {
        let json = Activity::of(Some("Hades"), true, 7).to_json();
        let buttons = json["buttons"].as_array().unwrap();
        assert_eq!(buttons.len(), 2);
        for button in buttons {
            assert!(button["url"].as_str().unwrap().starts_with("https://"));
            assert!(button["label"].as_str().unwrap().chars().count() <= 32);
        }
        assert_eq!(json["timestamps"]["start"], 7);
        assert_eq!(json["name"], "Hades with Rewarp");
    }

    #[test]
    fn long_names_are_cut() {
        let json = Activity::of(Some(&"ä".repeat(300)), true, 0).to_json();
        assert_eq!(json["details"].as_str().unwrap().chars().count(), 128);
    }

    #[test]
    fn frame_has_kind_and_length_in_front() {
        assert_eq!(
            frame(1, "{}").unwrap(),
            [1, 0, 0, 0, 2, 0, 0, 0, 0x7B, 0x7D]
        );
    }

    /// Plays Discord on pipe 0 of its own prefix: answers each message with the
    /// next of `answers`, then hangs up. Returns the messages it got.
    fn fake_discord(
        prefix: &str,
        answers: Vec<(u32, &'static str)>,
    ) -> std::thread::JoinHandle<Vec<Value>> {
        use std::os::windows::io::FromRawHandle;
        let name = HSTRING::from(format!("{prefix}0"));
        let handle = unsafe {
            CreateNamedPipeW(
                &name,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        assert!(!handle.is_invalid());
        let mut pipe = unsafe { File::from_raw_handle(handle.0) };
        std::thread::spawn(move || {
            let _ = unsafe { ConnectNamedPipe(raw(&pipe), None) };
            let mut got = Vec::new();
            for (kind, text) in answers {
                let mut head = [0u8; 8];
                pipe.read_exact(&mut head).unwrap();
                let length = u32::from_le_bytes(head[4..].try_into().unwrap());
                let mut body = vec![0u8; length as usize];
                pipe.read_exact(&mut body).unwrap();
                got.push(serde_json::from_slice(&body).unwrap());
                pipe.write_all(&frame(kind, text).unwrap()).unwrap();
            }
            // Stay until the client leaves, so it can read the last answer.
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            got
        })
    }

    fn test_prefix(name: &str) -> String {
        format!(r"\\.\pipe\rewarp-test-{}-{name}-", std::process::id())
    }

    #[test]
    fn greets_shows_and_clears() {
        let prefix = test_prefix("ok");
        let discord = fake_discord(
            &prefix,
            vec![(1, r#"{"evt":"READY"}"#), (1, "{}"), (1, "{}")],
        );
        let mut client = DiscordRpcClient::default();
        assert!(client.show_on(&prefix, "42", &Activity::of(None, true, 1)));
        assert!(client.is_connected_to("42"));
        assert!(!client.is_connected_to("43"));
        client.clear();
        assert!(!client.is_connected_to("42"));
        let got = discord.join().unwrap();
        assert_eq!(got[0], json!({ "v": 1, "client_id": "42" }));
        assert_eq!(got[1]["cmd"], "SET_ACTIVITY");
        assert_eq!(got[1]["nonce"], "rewarp-1");
        assert_eq!(got[2]["nonce"], "rewarp-2");
        assert!(got[2]["args"].get("activity").is_none());
    }

    #[test]
    fn refusal_closes_the_connection() {
        let prefix = test_prefix("no");
        let discord = fake_discord(&prefix, vec![(1, "{}"), (1, r#"{"evt":"ERROR"}"#)]);
        let mut client = DiscordRpcClient::default();
        assert!(!client.show_on(&prefix, "42", &Activity::of(None, true, 1)));
        assert!(!client.is_connected_to("42"));
        discord.join().unwrap();
    }

    #[test]
    fn a_silent_discord_does_not_hang_us() {
        let prefix = test_prefix("mute");
        let discord = fake_discord(&prefix, Vec::new());
        let start = Instant::now();
        let mut client = DiscordRpcClient::default();
        assert!(!client.show_on(&prefix, "42", &Activity::of(None, true, 1)));
        assert!(start.elapsed() >= MAX_WAIT);
        assert!(start.elapsed() < Duration::from_secs(4));
        discord.join().unwrap();
    }

    #[test]
    #[ignore = "needs a running Discord; greets it and shows nothing"]
    fn live_discord_answers() {
        assert!(Link::open(PIPE_PREFIX, crate::config::DISCORD_APP).is_some());
    }
}
