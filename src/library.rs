//! The list of the user's clips: a small SQLite database beside the video
//! files. The files are what matters. The list can be rebuilt from them,
//! except for what the user added: titles, stars, folders and bookmarks.

mod disk;
mod files;
mod import;
mod marks;
mod names;
pub mod rights;
mod room;
mod sync;
#[cfg(test)]
mod tests;
mod trash;

pub use disk::*;
pub use import::*;
pub use marks::Mark;
pub use names::*;
pub use room::StorageWarning;
pub use sync::Unread;
pub use trash::Deletable;

// Some of these are here for the submodules, which import all of this file.
use crate::clip_file::{read_video_facts, VideoFacts, UNFINISHED};
use crate::win32::unix_time;
use rusqlite::{params, Connection, ErrorCode, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long to wait while another connection writes.
const BUSY_WAIT: Duration = Duration::from_millis(5000);

pub const NOT_FOUND: &str = "This clip is not in the library any more";

/// Every column of the table with its type, in the order [`read_clip`] reads
/// them. All statements that name them one by one are made from this.
const COLUMNS: [(&str, &str); 17] = [
    ("id", "INTEGER PRIMARY KEY AUTOINCREMENT"),
    // What is known about the file. [`FILE_COLUMNS`] says where this ends.
    ("file_path", "TEXT NOT NULL UNIQUE"),
    ("thumb_path", "TEXT NOT NULL DEFAULT ''"),
    ("title", "TEXT NOT NULL"),
    ("game", "TEXT NOT NULL"),
    ("duration_secs", "REAL NOT NULL"),
    ("width", "INTEGER NOT NULL"),
    ("height", "INTEGER NOT NULL"),
    ("fps", "INTEGER NOT NULL"),
    ("codec", "TEXT NOT NULL"),
    ("size_bytes", "INTEGER NOT NULL"),
    ("created_at_unix", "INTEGER NOT NULL"),
    // What the user added, which finding the file again must not touch.
    ("favorite", "INTEGER NOT NULL DEFAULT 0"),
    ("collection", "TEXT"),
    ("bookmarks", "TEXT"),
    ("deleted_at_unix", "INTEGER"),
    ("smooth", "INTEGER NOT NULL DEFAULT 0"),
];
const FILE_COLUMNS: std::ops::Range<usize> = 1..12;

/// Column names with a comma between them, each put in place of `{}`.
fn list(columns: &[(&str, &str)], each: &str) -> String {
    columns.iter().map(|(name, _)| each.replace("{}", name)).collect::<Vec<_>>().join(", ")
}

fn create_table() -> String {
    let columns: Vec<String> = COLUMNS.iter().map(|(name, kind)| format!("{name} {kind}")).collect();
    format!("CREATE TABLE IF NOT EXISTS clips ({});", columns.join(", "))
}

/// Enters a file. If it is there already, only what is known about the file
/// is replaced, and it comes out of the Trash.
fn enter_file() -> &'static str {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let about = &COLUMNS[FILE_COLUMNS];
        format!(
            "INSERT INTO clips ({}) VALUES ({}) ON CONFLICT (file_path) DO UPDATE SET {}, deleted_at_unix = NULL",
            list(about, "{}"),
            list(about, "?"),
            list(&about[1..], "{} = excluded.{}"),
        )
    });
    &SQL
}

/// Read backwards it gives the newest clips first. Up to 2.6 there were two.
const CREATE_INDEX: &str = "
    CREATE INDEX IF NOT EXISTS clips_by_time ON clips (deleted_at_unix, created_at_unix, id);
    DROP INDEX IF EXISTS idx_clips_active_created;
    DROP INDEX IF EXISTS idx_clips_prune;";

/// One clip of the list. Also sent between our programs and kept in the drafts
/// of the editor as JSON, so the names used there are fixed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedClip {
    pub id: i64,
    #[serde(rename = "file_path")]
    pub file: String,
    #[serde(rename = "thumb_path")]
    pub picture: String,
    pub title: String,
    pub game: String,
    #[serde(rename = "duration_secs")]
    pub secs: f32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: String,
    #[serde(rename = "size_bytes")]
    pub bytes: u64,
    /// Seconds since 1970.
    #[serde(rename = "created_at_unix")]
    pub made_at: i64,
    pub favorite: bool,
    /// Folder the user put the clip in, nested ones as `A/B`.
    pub collection: Option<String>,
    #[serde(rename = "bookmarks_ms", default)]
    pub marks: Vec<Mark>,
    /// Its pictures were made smoother already; doing it again would only
    /// smear them.
    #[serde(default)]
    pub smooth: bool,
}

impl SavedClip {
    /// Short name of the resolution. Goes by the short and the long side, so
    /// that upright videos are named like lying ones.
    pub fn size_badge(&self) -> String {
        let short = self.width.min(self.height);
        let long = self.width.max(self.height);
        match short {
            _ if short >= 2160 || long >= 3840 => "4K".to_string(),
            1440.. => "1440p".to_string(),
            1080.. => "1080p".to_string(),
            1.. => format!("{short}p"),
            0 => "unknown".to_string(),
        }
    }

    pub fn length_text(&self) -> String {
        length_text(self.secs)
    }

    /// False if nothing could ever be read from its file: that is damaged, no
    /// video, or still being made. Such a file is not shown as a clip.
    pub fn is_readable(&self) -> bool {
        self.secs > 0.0 || self.width > 0
    }

    /// How long ago the clip was made, roughly.
    pub fn time_ago(&self, now_unix: i64) -> String {
        const MINUTE: i64 = 60;
        const HOUR: i64 = 60 * MINUTE;
        const DAY: i64 = 24 * HOUR;
        match now_unix.saturating_sub(self.made_at) {
            ..MINUTE => "Just now".to_string(),
            age @ ..HOUR => format!("{}m ago", age / MINUTE),
            age @ ..DAY => format!("{}h ago", age / HOUR),
            age => format!("{}d ago", age / DAY),
        }
    }
}

/// The clips for which [`SavedClip::is_readable`] is true.
const READABLE: &str = "(duration_secs > 0 OR width > 0)";

/// Length as `minutes:seconds`. Clips are short, so there are no hours.
pub fn length_text(secs: f32) -> String {
    // The cast turns negative and invalid lengths into 0.
    let secs = secs.round() as u64;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// One connection to the list. Can be handed to another thread; sharing it
/// needs a lock.
pub struct ClipStore {
    conn: Connection,
}

impl ClipStore {
    /// Opens the list, making or upgrading it as needed. A damaged file is an
    /// error, so that the caller can set it aside and start afresh.
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(dir) = db_path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("create folder: {e}"))?;
        }
        let mut conn = Connection::open(db_path).map_err(|e| format!("open the list of clips: {e}"))?;
        prepare_database(&mut conn).map_err(|e| format!("bring the list of clips up to date: {e}"))?;
        Ok(Self { conn })
    }

    /// The list in the folder for settings and other data.
    pub fn open_in(data_dir: &Path) -> Result<Self, String> {
        Self::open(&data_dir.join("clips.db"))
    }

    // ---- Building blocks, also for the submodules ----

    /// The clips chosen by the SQL that follows the table name. An entry that
    /// can't be read is left out, so that one bad one doesn't hide the rest.
    fn clips(&self, which: &str, args: impl rusqlite::Params) -> Result<Vec<SavedClip>, String> {
        let query = || -> rusqlite::Result<Vec<SavedClip>> {
            let sql = format!("SELECT {} FROM clips {which}", list(&COLUMNS, "{}"));
            let mut statement = self.conn.prepare_cached(&sql)?;
            let mut rows = statement.query(args)?;
            let mut clips = Vec::new();
            // Failing to get to the next row is different: then the list is
            // cut short, and the caller has to know.
            while let Some(row) = rows.next()? {
                clips.extend(read_clip(row).ok());
            }
            Ok(clips)
        };
        query().map_err(|e| e.to_string())
    }

    /// Runs one statement. That it matches no clip is no error.
    fn change(&self, sql: &str, args: impl rusqlite::Params) -> Result<(), String> {
        let mut statement = self.conn.prepare_cached(sql).map_err(|e| e.to_string())?;
        statement.execute(args).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// A clip that has to be there.
    fn clip(&self, id: i64) -> Result<SavedClip, String> {
        self.clip_by_id(id)?.ok_or_else(|| NOT_FOUND.to_string())
    }

    /// Finds a clip by exactly this path, also in the Trash.
    fn clip_by_file(&self, file: &str) -> Result<Option<SavedClip>, String> {
        Ok(self.clips("WHERE file_path = ?1", [file])?.pop())
    }

    /// Takes a clip off the list. Its files stay.
    fn forget(&self, id: i64) -> Result<(), String> {
        self.change("DELETE FROM clips WHERE id = ?1", [id])
    }

    // ---- Reading ----

    /// All clips outside the Trash, newest first.
    pub fn listed_clips(&self) -> Result<Vec<SavedClip>, String> {
        self.clips(&format!("WHERE deleted_at_unix IS NULL AND {READABLE} ORDER BY created_at_unix DESC, id DESC"), [])
    }

    /// These and the files that could never be read. They become clips once they
    /// can be.
    pub fn found_files(&self) -> Result<Vec<SavedClip>, String> {
        self.clips("WHERE deleted_at_unix IS NULL", [])
    }

    /// Finds a clip, also in the Trash.
    pub fn clip_by_id(&self, id: i64) -> Result<Option<SavedClip>, String> {
        Ok(self.clips("WHERE id = ?1", [id])?.pop())
    }

    // ---- Changing ----

    /// Enters a file in the list. If it is there already, what is known about
    /// the file is replaced and what the user added is kept.
    pub fn add_clip(
        &self,
        file: &Path,
        clips_root: &Path,
        title: &str,
        game: &str,
        meta: &VideoFacts,
        created_at_unix: i64,
    ) -> Result<SavedClip, String> {
        ensure_thumbnail(file, &picture_for(clips_root, file), meta.duration_secs);
        self.enter_clip(file, clips_root, title, game, meta, created_at_unix)
    }

    /// Like [`Self::add_clip`], but only uses a picture that is there
    /// already. Making one takes too long under the recorder's lock.
    pub fn enter_clip(
        &self,
        file: &Path,
        clips_root: &Path,
        title: &str,
        game: &str,
        meta: &VideoFacts,
        created_at_unix: i64,
    ) -> Result<SavedClip, String> {
        let path = file.to_string_lossy();
        let size_bytes = fs::metadata(file).map_or(0, |found| found.len());
        let picture = picture_for(clips_root, file);
        let picture = if picture.exists() {
            picture.to_string_lossy()
        } else {
            "".into()
        };

        // One statement, so that a clip is never lost halfway through.
        self.change(
            enter_file(),
            params![
                path,
                picture,
                title,
                game,
                storable_secs(meta.duration_secs),
                meta.width,
                meta.height,
                meta.fps,
                meta.codec,
                storable_size(size_bytes),
                created_at_unix,
            ],
        )
        .map_err(|e| format!("add the clip: {e}"))?;
        let entered = self.clip_by_file(&path).ok().flatten();
        entered.ok_or_else(|| "the new clip is not in the list".to_string())
    }

    /// Turns the star of a clip on or off and returns whether it is on now.
    pub fn toggle_favorite(&self, id: i64) -> Result<bool, String> {
        // A single statement, as another connection may do the same. All rows
        // are read, because only then is the change committed.
        let toggle = || -> rusqlite::Result<Vec<bool>> {
            let mut statement = self.conn.prepare_cached(
                "UPDATE clips SET favorite = (favorite = 0) WHERE id = ?1 RETURNING favorite",
            )?;
            let states = statement.query_map([id], |row| row.get(0))?.collect();
            states
        };
        let states = toggle().map_err(|e| e.to_string())?;
        states.first().copied().ok_or_else(|| NOT_FOUND.to_string())
    }

    /// Notes what changed about the file when it was cut or converted.
    pub fn clip_was_edited(
        &self,
        id: i64,
        meta: &VideoFacts,
        size_bytes: u64,
    ) -> Result<(), String> {
        self.change(
            "UPDATE clips SET duration_secs = ?2, width = ?3, height = ?4, fps = ?5,
                              codec = ?6, size_bytes = ?7
             WHERE id = ?1",
            params![
                id,
                storable_secs(meta.duration_secs),
                meta.width,
                meta.height,
                meta.fps,
                meta.codec,
                storable_size(size_bytes),
            ],
        )
    }

    /// Notes that the clip and its picture are somewhere else now.
    pub fn replace_file(&self, id: i64, file: &Path, picture: &Path) -> Result<(), String> {
        self.change(
            "UPDATE clips SET file_path = ?2, thumb_path = ?3 WHERE id = ?1",
            params![id, file.to_string_lossy(), picture.to_string_lossy()],
        )
    }

    /// Replaces all bookmarks of a clip.
    pub fn set_bookmarks(&self, id: i64, marks: &[Mark]) -> Result<(), String> {
        self.change(
            "UPDATE clips SET bookmarks = ?2 WHERE id = ?1",
            params![id, marks::to_text(marks)],
        )
    }

    /// Notes that the pictures of a clip were made smoother.
    pub fn set_smooth(&self, id: i64) -> Result<(), String> {
        self.change("UPDATE clips SET smooth = 1 WHERE id = ?1", [id])
    }
}

// ---- Setting up ----------------------------------------------------------

/// Brings a new, old or current database into the shape this version needs.
fn prepare_database(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_WAIT)?;
    use_wal(conn)?;
    // Looking first keeps an up-to-date database free of write locks, so
    // opening it need not wait for another connection.
    if !is_current(conn)? {
        set_up_tables(conn)?;
    }
    read_through(conn)
}

/// Lets others read while one connection writes. The setting is kept in the
/// file, and SQLite does not always wait when two connections make the switch
/// at once. An error here would get a healthy database set aside, so try again.
fn use_wal(conn: &Connection) -> rusqlite::Result<()> {
    let give_up = Instant::now() + BUSY_WAIT;
    loop {
        // Answers with the mode in use, which is another for `:memory:`.
        match conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(())) {
            Err(e)
                if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && Instant::now() < give_up =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

fn is_current(conn: &Connection) -> rusqlite::Result<bool> {
    let has_index = "SELECT EXISTS (SELECT 1 FROM pragma_index_list('clips') WHERE name = 'clips_by_time')";
    Ok(conn.query_row(has_index, [], |row| row.get(0))? && missing_columns(conn)?.is_empty())
}

/// What the versions that made the table had no column for yet.
fn missing_columns(conn: &Connection) -> rusqlite::Result<Vec<(&'static str, &'static str)>> {
    let mut query = conn.prepare("SELECT name FROM pragma_table_info('clips')")?;
    let there: HashSet<String> = query.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
    Ok(COLUMNS.into_iter().filter(|(name, _)| !there.contains(*name)).collect())
}

/// All or nothing: if any step fails the database stays as it was. Holding the
/// write lock from the start keeps two programs from upgrading at once.
fn set_up_tables(conn: &mut Connection) -> rusqlite::Result<()> {
    let change = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    change.execute_batch(&create_table())?;
    for (name, kind) in missing_columns(&change)? {
        change.execute_batch(&format!("ALTER TABLE clips ADD COLUMN {name} {kind}"))?;
    }
    change.execute_batch(CREATE_INDEX)?;
    change.commit()
}

/// Reads the table once. SQLite opens a file with damage further in without
/// complaint, and the list would then fail each time with no way out. The
/// column is in no index, which makes SQLite read the table itself.
fn read_through(conn: &Connection) -> rusqlite::Result<()> {
    conn.query_row("SELECT count(codec) FROM clips", [], |_| Ok(()))
}

// ---- Values --------------------------------------------------------------

/// Reads a row of [`COLUMNS`]. Impossible numbers become 0, "unknown".
fn read_clip(row: &Row) -> rusqlite::Result<SavedClip> {
    let number = |column: usize, min: u32, max: u32| -> rusqlite::Result<u32> {
        let value = u32::try_from(row.get::<_, i64>(column)?).unwrap_or(0);
        Ok(if (min..=max).contains(&value) {
            value
        } else {
            0
        })
    };
    // Damaged bookmarks are no reason to hide the clip.
    let bookmarks: Option<String> = row.get(14).unwrap_or_default();
    Ok(SavedClip {
        file: row.get(1)?,
        picture: row.get(2)?,
        secs: row.get(5)?,
        bytes: u64::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
        made_at: row.get(11)?,
        marks: marks::from_text(&bookmarks.unwrap_or_default()),
        id: row.get(0)?,
        title: row.get(3)?,
        game: row.get(4)?,
        width: number(6, 16, 16384)?,
        height: number(7, 16, 16384)?,
        fps: number(8, 1, 480)?,
        codec: row.get(9)?,
        favorite: row.get(12)?,
        collection: row.get(13)?,
        smooth: row.get(16)?,
    })
}

/// SQLite stores "not a number" as null, which the column refuses.
fn storable_secs(secs: f32) -> f32 {
    if secs.is_nan() {
        0.0
    } else {
        secs
    }
}

/// SQLite's numbers are signed.
fn storable_size(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}
