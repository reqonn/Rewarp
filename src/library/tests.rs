//! Tests of the list itself. None of them deletes a clip through the library,
//! as that would fill the Recycle Bin of whoever runs them.

use super::*;
use crate::test_dir::TestDir;

fn meta(width: u32, height: u32) -> Mp4Metadata {
    Mp4Metadata {
        duration_secs: 12.5,
        width,
        height,
        fps: 60,
        codec: "H.264".to_string(),
        track_count: 1,
    }
}

fn memory() -> ClipLibrary {
    ClipLibrary::open(Path::new(":memory:")).unwrap()
}

/// Enters a clip whose file does not exist, which needs no disk.
fn add(library: &ClipLibrary, dir: &Path, name: &str, created: i64) -> ClipRecord {
    let file = dir.join(name);
    let clip = library.register_clip(&file, dir, name, "Hades", &meta(1920, 1080), created);
    clip.unwrap()
}

fn sample(width: u32, height: u32, duration_secs: f32) -> ClipRecord {
    ClipRecord {
        id: 1,
        file_path: "a.mp4".to_string(),
        thumb_path: String::new(),
        title: String::new(),
        game: String::new(),
        duration_secs,
        width,
        height,
        fps: 60,
        codec: String::new(),
        size_bytes: 1,
        created_at_unix: 0,
        favorite: false,
        collection: None,
        bookmarks_ms: Vec::new(),
    }
}

#[test]
fn texts_of_a_clip() {
    for (width, height, badge) in [
        (1920, 1080, "1080p"),
        (1080, 1920, "1080p"),
        (3840, 1600, "4K"),
        (3440, 1440, "1440p"),
        (1280, 720, "720p"),
        (1920, 800, "800p"),
        (0, 0, "unknown"),
        (0, 1080, "unknown"),
    ] {
        assert_eq!(sample(width, height, 0.0).resolution_badge(), badge);
    }
    for (secs, text) in [
        (0.0, "0:00"),
        (9.4, "0:09"),
        (59.5, "1:00"),
        (3661.0, "61:01"),
        (-5.0, "0:00"),
    ] {
        assert_eq!(sample(0, 0, secs).duration_str(), text);
    }
    for (age, text) in [
        (-9, "Just now"),
        (59, "Just now"),
        (60, "1m ago"),
        (3599, "59m ago"),
        (3600, "1h ago"),
        (86_399, "23h ago"),
        (86_400, "1d ago"),
    ] {
        assert_eq!(sample(0, 0, 0.0).relative_time(age), text);
    }
}

#[test]
fn lists_newest_first_without_the_trash() {
    let dir = TestDir::new("library-list");
    let library = memory();
    let ids: Vec<i64> = [("a", 1), ("b", 2), ("c", 2), ("d", 9)]
        .iter()
        .map(|(name, created)| add(&library, &dir, name, *created).id)
        .collect();
    library
        .change(
            "UPDATE clips SET deleted_at_unix = 5 WHERE id = ?1",
            [ids[3]],
        )
        .unwrap();
    let listed: Vec<i64> = library
        .list_active_clips()
        .unwrap()
        .iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(listed, [ids[2], ids[1], ids[0]]);
    assert_eq!(library.clips("", []).unwrap().len(), 4);
    assert!(library.get_by_id(ids[3]).unwrap().is_some());
    library.forget(ids[3]).unwrap();
    assert_eq!(library.get_by_id(ids[3]), Ok(None));
    assert_eq!(library.clip(ids[3]), Err(NOT_FOUND.to_string()));
}

#[test]
fn registering_again_keeps_what_the_user_added() {
    let dir = TestDir::new("library-again");
    let library = memory();
    let file = dir.join("a.mkv");
    fs::write(&file, "12345").unwrap();
    let first = library
        .register_clip(&file, &dir, "Old", "Hades", &meta(1920, 1080), 1)
        .unwrap();
    assert_eq!((first.size_bytes, first.thumb_path.as_str()), (5, ""));
    assert_eq!(library.toggle_favorite(first.id), Ok(true));
    library.set_bookmarks(first.id, &[8400, 1200]).unwrap();
    library
        .change(
            "UPDATE clips SET collection = 'A/B', deleted_at_unix = 3",
            [],
        )
        .unwrap();

    let again = library
        .register_clip(&file, &dir, "New", "Rust", &meta(1280, 720), 2)
        .unwrap();
    assert_eq!((again.id, again.favorite), (first.id, true));
    assert_eq!(again.collection.as_deref(), Some("A/B"));
    assert_eq!(again.bookmarks_ms, [8400, 1200]);
    assert_eq!((again.title.as_str(), again.game.as_str()), ("New", "Rust"));
    assert_eq!((again.width, again.created_at_unix), (1280, 2));
    assert_eq!(library.list_active_clips().unwrap(), [again]);
}

#[test]
fn changes_single_things() {
    let dir = TestDir::new("library-change");
    let library = memory();
    let clip = add(&library, &dir, "a.mp4", 1);
    assert_eq!(library.toggle_favorite(clip.id), Ok(true));
    assert_eq!(library.toggle_favorite(clip.id), Ok(false));
    assert_eq!(library.toggle_favorite(99), Err(NOT_FOUND.to_string()));

    library
        .update_clip_after_edit(clip.id, &meta(640, 360), 77)
        .unwrap();
    library
        .replace_file(clip.id, Path::new("b.mp4"), Path::new("b.jpg"))
        .unwrap();
    let expected = ClipRecord {
        width: 640,
        height: 360,
        size_bytes: 77,
        file_path: "b.mp4".to_string(),
        thumb_path: "b.jpg".to_string(),
        ..clip
    };
    assert_eq!(library.get_by_path("b.mp4"), Ok(Some(expected)));
    assert_eq!(library.get_by_path("B.mp4"), Ok(None));
}

#[test]
fn damaged_entries_do_not_hide_the_rest() {
    let dir = TestDir::new("library-odd");
    let library = memory();
    let odd = library
        .register_clip(&dir.join("a"), &dir, "", "", &meta(u32::MAX, 8), 1)
        .unwrap();
    assert_eq!((odd.width, odd.height), (0, 0));
    let stored: i64 = library
        .conn
        .query_row("SELECT width FROM clips", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stored, i64::from(u32::MAX));

    let bad = add(&library, &dir, "b", 2);
    library
        .change("UPDATE clips SET title = x'ff' WHERE id = ?1", [bad.id])
        .unwrap();
    library
        .change(
            "UPDATE clips SET size_bytes = -4, fps = 481, bookmarks = '1200, x,-1,8400,4294967296'
             WHERE id = ?1",
            [odd.id],
        )
        .unwrap();
    let listed = library.list_active_clips().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].size_bytes, listed[0].fps), (0, 0));
    assert_eq!(listed[0].bookmarks_ms, [1200, 8400]);
}

/// A database from before bookmarks, with one clip in it.
fn old_database(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    let table = CREATE_TABLE.replace("deleted_at_unix INTEGER,", "deleted_at_unix INTEGER");
    conn.execute_batch(&table.replace("bookmarks TEXT", ""))
        .unwrap();
    assert!(!has_bookmarks(&conn).unwrap());
    conn.execute_batch(
        "INSERT INTO clips VALUES
         (7, 'a.mp4', '', 'Ace', 'Hades', 3.5, 1920, 1080, 60, 'H.264', 9, 1, 1, 'A', NULL)",
    )
    .unwrap();
    conn
}

#[test]
fn upgrades_an_old_database() {
    let dir = TestDir::new("library-old");
    let path = dir.join("clips.db");
    drop(old_database(&path));
    for _ in 0..2 {
        let library = ClipLibrary::open(&path).unwrap();
        let clip = library.clip(7).unwrap();
        assert_eq!((clip.title.as_str(), clip.favorite), ("Ace", true));
        library.set_bookmarks(7, &[1, 2]).unwrap();
        assert_eq!(library.clip(7).unwrap().bookmarks_ms, [1, 2]);
        assert!(is_current(&library.conn).unwrap());
    }
}

#[test]
fn a_failed_upgrade_changes_nothing() {
    let dir = TestDir::new("library-failed");
    let path = dir.join("clips.db");
    // A table where an index should go makes the last step fail.
    let conn = old_database(&path);
    conn.execute_batch("CREATE TABLE idx_clips_prune (x)")
        .unwrap();
    let error = ClipLibrary::open(&path).err().unwrap();
    assert!(error.starts_with("init schema: "), "{error}");
    assert!(!has_bookmarks(&conn).unwrap());
    conn.execute_batch("DROP TABLE idx_clips_prune").unwrap();
    assert_eq!(
        ClipLibrary::open(&path).unwrap().clip(7).unwrap().title,
        "Ace"
    );
}

#[test]
fn a_damaged_database_is_an_error() {
    let dir = TestDir::new("library-damaged");
    let path = dir.join("clips.db");
    fs::write(&path, "this is no database ".repeat(400)).unwrap();
    let error = ClipLibrary::open(&path).err().unwrap();
    assert!(error.starts_with("init schema: "), "{error}");
    // It must be possible to set the file aside now.
    fs::rename(&path, dir.join("damaged.db")).unwrap();

    let library = ClipLibrary::open(&path).unwrap();
    (0..200).for_each(|n| drop(add(&library, &dir, &format!("{n}.mp4"), n)));
    drop(library);
    let mut bytes = fs::read(&path).unwrap();
    bytes[4096..].fill(0x5a);
    fs::write(&path, bytes).unwrap();
    assert!(ClipLibrary::open(&path).is_err());
}

#[test]
fn several_can_open_at_once() {
    let dir = TestDir::new("library-many");
    let path = dir.join("new").join("clips.db");
    std::thread::scope(|scope| {
        let open = || ClipLibrary::open(&path).map(|library| library.clips("", []));
        let threads: Vec<_> = (0..8).map(|_| scope.spawn(open)).collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), Ok(Ok(Vec::new())));
        }
    });
    // Opening waits for nobody once the database is set up.
    let writer = ClipLibrary::open(&path).unwrap();
    writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = Instant::now();
    assert!(ClipLibrary::open(&path).is_ok());
    assert!(started.elapsed() < BUSY_WAIT);
}

/// For trying a copy of a real library: `REWARP_TEST_DB` is the copy.
#[test]
#[ignore]
fn reads_a_copy_of_a_real_library() {
    let path = PathBuf::from(std::env::var_os("REWARP_TEST_DB").expect("REWARP_TEST_DB"));
    let columns = "SELECT id, file_path, title, game, favorite, collection, bookmarks FROM clips ORDER BY id";
    let dump = || {
        let db = Connection::open(&path).unwrap();
        let mut query = db.prepare(columns).unwrap();
        let rows = query.query_map([], |row| {
            Ok(format!("{:?}", (0..7).map(|i| row.get::<_, rusqlite::types::Value>(i)).collect::<Vec<_>>()))
        });
        rows.unwrap().collect::<Result<Vec<_>, _>>().unwrap()
    };
    let before = dump();
    let library = ClipLibrary::open(&path).unwrap();
    assert_eq!(dump(), before, "opening must not change anything");
    let active = library.list_active_clips().unwrap();
    let deleted = library.list_deleted_clips().unwrap();
    assert_eq!(active.len() + deleted.len(), before.len());
    for clip in active.iter().chain(&deleted) {
        assert_eq!(library.get_by_id(clip.id).unwrap().unwrap().file_path, clip.file_path);
    }
    let first = active.first().expect("a clip").id;
    library.toggle_favorite(first).unwrap();
    library.toggle_favorite(first).unwrap();
    assert_eq!(dump(), before);
    println!("{} clips, {} in the trash", active.len(), deleted.len());
}

#[test]
fn hidden_recordings_move_beside_the_clips() {
    let dir = TestDir::new("hidden_recordings");
    let root: &Path = &dir;
    let hidden = crate::recorder::recording_folder(root).join("Hades");
    fs::create_dir_all(&hidden).unwrap();
    fs::create_dir_all(root.join("Hades")).unwrap();
    for file in [hidden.join("a.mp4"), hidden.join("b.mp4"), root.join("Hades").join("a.mp4")] {
        fs::write(file, "video").unwrap();
    }
    let library = memory();
    let clip = library.register_clip(&hidden.join("a.mp4"), root, "a", "Hades", &meta(1920, 1080), 5).unwrap();
    library.bring_out_recordings(root);
    // The name was taken, and the clip that has it is not touched.
    let moved = library.get_by_id(clip.id).unwrap().unwrap();
    assert_eq!(Path::new(&moved.file_path), root.join("Hades").join("a_2.mp4"));
    assert!(["a.mp4", "a_2.mp4", "b.mp4"].iter().all(|f| root.join("Hades").join(f).is_file()));
    let left: Vec<_> = scan_media_files(&crate::recorder::recording_folder(root));
    assert!(left.is_empty() && !root.join(".rewarp").exists());
}
