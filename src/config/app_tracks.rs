//! The programs whose sound has a volume and a track of its own.
//!
//! Each has a fixed slot, and its sound is recorded under the slot's number.
//! So taking one off the list never gives its sound the name of another.

use super::{ProgramSound, SoundSettings};

pub const APP_TRACKS: usize = 4;

/// The most a clip has: also the mix, the game, everything else and the
/// microphone.
pub const SOUND_TRACKS: usize = APP_TRACKS + 4;

/// What the track of each slot is called; empty where nobody knows.
pub type AppNames = [String; APP_TRACKS];

/// "discord.exe" as "Discord".
pub fn app_name(exe: &str) -> String {
    let name = exe.trim();
    let bare = name.len().checked_sub(4).and_then(|at| Some((name.get(..at)?, name.get(at..)?)));
    let name = bare.filter(|(_, end)| end.eq_ignore_ascii_case(".exe")).map_or(name, |(name, _)| name);
    let mut letters = name.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

pub fn same_app(a: &str, b: &str) -> bool {
    app_name(a).eq_ignore_ascii_case(&app_name(b))
}

impl ProgramSound {
    pub fn is_used(&self) -> bool {
        self.on && !self.app.trim().is_empty() && !self.app.trim().eq_ignore_ascii_case("None")
    }
}

impl SoundSettings {
    /// One for each slot, used or not.
    pub fn apps(&self) -> [&ProgramSound; APP_TRACKS] {
        [&self.voice, &self.music, &self.third, &self.fourth]
    }

    pub fn apps_mut(&mut self) -> [&mut ProgramSound; APP_TRACKS] {
        [&mut self.voice, &mut self.music, &mut self.third, &mut self.fourth]
    }

    /// The names of the tracks a clip gets, if it gets more than one.
    pub fn app_names(&self) -> Option<AppNames> {
        let name = |app: &ProgramSound| if app.is_used() { app_name(&app.app) } else { String::new() };
        self.separate_tracks.then(|| self.apps().map(name))
    }

    pub fn records_game(&self) -> bool {
        self.game && self.output_volume > 0
    }

    pub fn records_rest(&self) -> bool {
        !self.only_game && self.rest_volume > 0
    }

    /// The programs to record apart from the others. As loud as they are and in
    /// one track with them there is nothing to tell apart.
    pub fn recorded_apart(&self) -> [Option<&str>; APP_TRACKS] {
        let all_apart = self.separate_tracks || !self.records_rest();
        self.apps().map(|app| (app.is_used() && (all_apart || app.volume != self.rest_volume)).then_some(app.app.as_str()))
    }

    /// How many sounds are recorded at the same time, each by itself. The
    /// microphone always counts, as a key switches it on.
    pub fn recorded_at_once(&self) -> usize {
        let apps = self.recorded_apart().iter().flatten().count();
        let rest = self.separate_tracks && self.records_rest();
        2 + apps + usize::from(rest)
    }

    pub fn has_app(&self, exe: &str) -> bool {
        self.apps().iter().any(|app| app.is_used() && same_app(&app.app, exe))
    }

    /// Gives the program a track: the one it had, or one nobody had, so that what
    /// is recorded already keeps its name. False if all are taken.
    pub fn add_app(&mut self, exe: &str) -> bool {
        if self.has_app(exe) {
            return true;
        }
        let free = self.apps_mut().into_iter().filter(|app| !app.is_used()).min_by_key(|app| match app.app.trim() {
            had if same_app(had, exe) => 0,
            "" | "None" => 1,
            _ => 2,
        });
        let Some(free) = free else { return false };
        *free = ProgramSound { app: exe.trim().to_owned(), on: true, volume: 100 };
        true
    }

    pub fn remove_app(&mut self, exe: &str) {
        for app in self.apps_mut() {
            if same_app(&app.app, exe) {
                app.on = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_go_by_a_plain_name() {
        for (exe, name) in [("discord.exe", "Discord"), (" Spotify.EXE ", "Spotify"), ("obs64", "Obs64"), (".exe", ""), ("", ""), ("éxe", "Éxe")] {
            assert_eq!(app_name(exe), name);
        }
        assert!(same_app("Discord.exe", "discord") && !same_app("a.exe", "b.exe"));
    }

    #[test]
    fn a_slot_goes_back_to_its_program() {
        let mut sound = SoundSettings { separate_tracks: true, ..Default::default() };
        sound.add_app("brave.exe");
        let slots = sound.app_names().unwrap();
        sound.remove_app("Discord.exe");
        sound.add_app("obs64.exe");
        let names = sound.app_names().unwrap();
        assert!(names[0].is_empty() && names.contains(&"Obs64".to_owned()), "Discord's is taken last");
        sound.remove_app("brave.exe");
        sound.add_app("Discord.exe");
        sound.add_app("Brave.exe");
        let names = sound.app_names().unwrap();
        assert_eq!((&names[0], names.iter().position(|n| n == "Brave")), (&slots[0], slots.iter().position(|n| n == "Brave")));
    }

    #[test]
    fn a_program_keeps_its_slot_when_another_goes() {
        let mut sound = SoundSettings { separate_tracks: true, ..Default::default() };
        assert_eq!(sound.app_names().unwrap(), ["Discord", "", "", ""]);
        for app in ["Spotify.exe", "spotify.exe", "brave.exe", "obs64.exe"] {
            assert!(sound.add_app(app));
        }
        assert_eq!(sound.app_names().unwrap(), ["Discord", "Spotify", "Brave", "Obs64"]);
        assert!(!sound.add_app("a.exe"));
        sound.remove_app("DISCORD.exe");
        assert_eq!(sound.app_names().unwrap(), ["", "Spotify", "Brave", "Obs64"]);
        assert!(sound.add_app("a.exe") && !sound.has_app("discord.exe"));
        assert_eq!(sound.app_names().unwrap()[0], "A");
        sound.separate_tracks = false;
        assert_eq!(sound.recorded_apart(), [None; 4]);
        sound.music.volume = 50;
        assert_eq!(sound.recorded_apart(), [None, Some("Spotify.exe"), None, None]);
        sound.rest_volume = 50;
        assert_eq!(sound.recorded_apart(), [Some("a.exe"), None, Some("brave.exe"), Some("obs64.exe")]);
        sound.only_game = true;
        assert!(sound.recorded_apart().iter().all(Option::is_some));
        assert_eq!(sound.app_names(), None);
    }
}
