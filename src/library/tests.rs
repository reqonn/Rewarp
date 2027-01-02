//! Tests of the list itself. None of them deletes a clip through the library,
//! as that would fill the Recycle Bin of whoever runs them.

use super::*;
use crate::clip_file::test_files::in_parts;
use crate::clip_tag::ClipTag;
use crate::test_dir::TestDir;
use std::io::Write;

fn meta(width: u32, height: u32) -> VideoFacts {
    VideoFacts {
        duration_secs: 12.5,
        width,
        height,
        fps: 60,
        codec: "H.264".to_string(),
        track_count: 1,
    }
}

fn memory() -> ClipStore {
    ClipStore::open(Path::new(":memory:")).unwrap()
}

/// Enters a clip whose file does not exist, which needs no disk.
fn add(library: &ClipStore, dir: &Path, name: &str, created: i64) -> SavedClip {
    let file = dir.join(name);
    let clip = library.add_clip(&file, dir, name, "Hades", &meta(1920, 1080), created);
    clip.unwrap()
}

fn sample(width: u32, height: u32, duration_secs: f32) -> SavedClip {
    SavedClip {
        file: "a.mp4".to_string(),
        picture: String::new(),
        secs: duration_secs,
        bytes: 1,
        made_at: 0,
        marks: Vec::new(),
        blurred: false,
        id: 1,
        title: String::new(),
        game: String::new(),
        width,
        height,
        fps: 60,
        codec: String::new(),
        favorite: false,
        collection: None,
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
        assert_eq!(sample(width, height, 0.0).size_badge(), badge);
    }
    for (secs, text) in [
        (0.0, "0:00"),
        (9.4, "0:09"),
        (59.5, "1:00"),
        (3661.0, "61:01"),
        (-5.0, "0:00"),
    ] {
        assert_eq!(sample(0, 0, secs).length_text(), text);
    }
    assert!(sample(1920, 1080, 0.0).is_readable() && sample(0, 0, 0.1).is_readable());
    assert!(!sample(0, 0, 0.0).is_readable());
    for (age, text) in [
        (-9, "Just now"),
        (59, "Just now"),
        (60, "1m ago"),
        (3599, "59m ago"),
        (3600, "1h ago"),
        (86_399, "23h ago"),
        (86_400, "1d ago"),
    ] {
        assert_eq!(sample(0, 0, 0.0).time_ago(age), text);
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
        .listed_clips()
        .unwrap()
        .iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(listed, [ids[2], ids[1], ids[0]]);
    assert_eq!(library.clips("", []).unwrap().len(), 4);
    assert!(library.clip_by_id(ids[3]).unwrap().is_some());
    library.forget(ids[3]).unwrap();
    assert_eq!(library.clip_by_id(ids[3]), Ok(None));
    assert_eq!(library.clip(ids[3]), Err(NOT_FOUND.to_string()));
}

#[test]
fn registering_again_keeps_what_the_user_added() {
    let dir = TestDir::new("library-again");
    let library = memory();
    let file = dir.join("a.mkv");
    fs::write(&file, "12345").unwrap();
    let first = library
        .add_clip(&file, &dir, "Old", "Hades", &meta(1920, 1080), 1)
        .unwrap();
    assert_eq!((first.bytes, first.picture.as_str()), (5, ""));
    assert_eq!(library.toggle_favorite(first.id), Ok(true));
    library.set_blurred(first.id).unwrap();
    library.set_bookmarks(first.id, &[8400, 1200].map(Mark::plain)).unwrap();
    library
        .change(
            "UPDATE clips SET collection = 'A/B', deleted_at_unix = 3",
            [],
        )
        .unwrap();

    let again = library
        .add_clip(&file, &dir, "New", "Rust", &meta(1280, 720), 2)
        .unwrap();
    assert_eq!((again.id, again.favorite, again.blurred), (first.id, true, true));
    assert_eq!(again.collection.as_deref(), Some("A/B"));
    assert_eq!(again.marks, [8400, 1200].map(Mark::plain));
    assert_eq!((again.title.as_str(), again.game.as_str()), ("New", "Rust"));
    assert_eq!((again.width, again.made_at), (1280, 2));
    assert_eq!(library.listed_clips().unwrap(), [again]);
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
        .clip_was_edited(clip.id, &meta(640, 360), 77)
        .unwrap();
    library
        .replace_file(clip.id, Path::new("b.mp4"), Path::new("b.jpg"))
        .unwrap();
    let expected = SavedClip {
        bytes: 77,
        file: "b.mp4".to_string(),
        picture: "b.jpg".to_string(),
        width: 640,
        height: 360,
        ..clip
    };
    assert_eq!(library.clip_by_file("b.mp4"), Ok(Some(expected)));
    assert_eq!(library.clip_by_file("B.mp4"), Ok(None));
}

#[test]
fn damaged_entries_do_not_hide_the_rest() {
    let dir = TestDir::new("library-odd");
    let library = memory();
    let odd = library
        .add_clip(&dir.join("a"), &dir, "", "", &meta(u32::MAX, 8), 1)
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
    let listed = library.listed_clips().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].bytes, listed[0].fps), (0, 0));
    assert_eq!(listed[0].marks, [1200, 8400].map(Mark::plain));
}

/// The names of the columns a database does not have.
fn missing(conn: &Connection) -> Vec<&'static str> {
    missing_columns(conn).unwrap().into_iter().map(|(name, _)| name).collect()
}

/// A database from before there were bookmarks, with one clip in it.
fn old_database(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    let mut table = create_table();
    for later in ["bookmarks TEXT, ", ", blurred INTEGER NOT NULL DEFAULT 0"] {
        assert!(table.contains(later));
        table = table.replace(later, "");
    }
    conn.execute_batch(&table).unwrap();
    assert_eq!(missing(&conn), ["bookmarks", "blurred"]);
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
        let library = ClipStore::open(&path).unwrap();
        let clip = library.clip(7).unwrap();
        assert_eq!((clip.title.as_str(), clip.favorite, clip.blurred), ("Ace", true, false));
        library.set_bookmarks(7, &[1, 2].map(Mark::plain)).unwrap();
        assert_eq!(library.clip(7).unwrap().marks, [1, 2].map(Mark::plain));
        assert!(is_current(&library.conn).unwrap());
    }
}

#[test]
fn a_failed_upgrade_changes_nothing() {
    let dir = TestDir::new("library-failed");
    let path = dir.join("clips.db");
    // A table where an index should go makes the last step fail.
    let conn = old_database(&path);
    conn.execute_batch("CREATE TABLE clips_by_time (x)").unwrap();
    let error = ClipStore::open(&path).err().unwrap();
    assert!(error.starts_with("bring the list of clips up to date: "), "{error}");
    assert_eq!(missing(&conn), ["bookmarks", "blurred"]);
    conn.execute_batch("DROP TABLE clips_by_time").unwrap();
    assert_eq!(
        ClipStore::open(&path).unwrap().clip(7).unwrap().title,
        "Ace"
    );
}

#[test]
fn a_clip_that_was_moved_meanwhile_stays_on_the_list() {
    let library = memory();
    let clip = add(&library, Path::new("C:/clips"), "a.mp4", 1);
    let moved = Path::new("C:/clips/Hades/a.mp4");
    library.replace_file(clip.id, moved, Path::new("")).unwrap();
    assert!(!library.forget_lost(&clip), "it has another file now");
    let now = library.clip_by_id(clip.id).unwrap().unwrap();
    assert_eq!(Path::new(&now.file), moved);
    assert!(library.forget_lost(&now));
    assert!(library.listed_clips().unwrap().is_empty());
}

#[test]
fn a_damaged_database_is_an_error() {
    let dir = TestDir::new("library-damaged");
    let path = dir.join("clips.db");
    fs::write(&path, "this is no database ".repeat(400)).unwrap();
    let error = ClipStore::open(&path).err().unwrap();
    assert!(error.starts_with("bring the list of clips up to date: "), "{error}");
    // It must be possible to set the file aside now.
    fs::rename(&path, dir.join("damaged.db")).unwrap();

    let library = ClipStore::open(&path).unwrap();
    (0..200).for_each(|n| drop(add(&library, &dir, &format!("{n}.mp4"), n)));
    drop(library);
    let mut bytes = fs::read(&path).unwrap();
    bytes[4096..].fill(0x5a);
    fs::write(&path, bytes).unwrap();
    assert!(ClipStore::open(&path).is_err());
}

#[test]
fn several_can_open_at_once() {
    let dir = TestDir::new("library-many");
    let path = dir.join("new").join("clips.db");
    std::thread::scope(|scope| {
        let open = || ClipStore::open(&path).map(|library| library.clips("", []));
        let threads: Vec<_> = (0..8).map(|_| scope.spawn(open)).collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), Ok(Ok(Vec::new())));
        }
    });
    // Opening waits for nobody once the database is set up.
    let writer = ClipStore::open(&path).unwrap();
    writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = Instant::now();
    assert!(ClipStore::open(&path).is_ok());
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
    let library = ClipStore::open(&path).unwrap();
    assert_eq!(dump(), before, "opening must not change anything");
    let active = library.listed_clips().unwrap();
    let deleted = library.clips_in_trash().unwrap();
    assert_eq!(active.len() + deleted.len(), before.len());
    for clip in active.iter().chain(&deleted) {
        assert_eq!(library.clip_by_id(clip.id).unwrap().unwrap().file, clip.file);
    }
    let first = active.first().expect("a clip").id;
    library.toggle_favorite(first).unwrap();
    library.toggle_favorite(first).unwrap();
    assert_eq!(dump(), before);
    println!("{} clips, {} in the trash", active.len(), deleted.len());
}

/// A file that is as long as an MP4 needs to be for the info of a clip.
fn put(file: &Path, inside: &[u8]) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let boxed = |tag: &[u8; 4], inside: &[u8]| [&(inside.len() as u32 + 8).to_be_bytes()[..], tag, inside].concat();
    fs::write(file, [boxed(b"ftyp", b"isom"), boxed(b"mdat", inside)].concat()).unwrap();
}

/// The name of the file, the title and the folder of every clip.
fn listed(library: &ClipStore) -> Vec<(String, String, Option<String>)> {
    let mut all: Vec<_> = library.clips("", []).unwrap().into_iter().map(|c| (c.file, c.title, c.collection)).collect();
    all.sort();
    all
}

#[test]
fn a_clips_folder_that_was_moved_keeps_every_clip() {
    let dir = TestDir::new("moved_folder");
    let (old, new) = (dir.join("old"), dir.join("new"));
    let library = memory();
    let mut ids = Vec::new();
    for (name, at) in [("Hades/a.mp4", 5), ("Hades/b.mkv", 6), ("c.mp4", 7)] {
        put(&old.join(name), name.as_bytes());
        let clip = library.add_clip(&old.join(name), &old, name, "Hades", &meta(1920, 1080), at).unwrap();
        library.put_in_folder(clip.id, Some("Best")).unwrap();
        ids.push(clip.id);
    }
    library.write_tag(ids[0]).unwrap();
    library.throw_away(ids[2], 50).unwrap();
    fs::create_dir_all(old.join(PICTURES)).unwrap();
    fs::write(picture_for(&old, &old.join("c.mp4")), "picture").unwrap();
    library.replace_file(ids[2], &old.join("c.mp4"), &picture_for(&old, &old.join("c.mp4"))).unwrap();

    fs::rename(&old, &new).unwrap();
    library.sync_folder(&new, Layout::ByGame).unwrap();
    let file = |id: i64| library.clip_by_id(id).unwrap().unwrap().file;
    for (id, name) in ids.iter().zip(["Hades/a.mp4", "Hades/b.mkv", "c.mp4"]) {
        assert_eq!(Path::new(&file(*id)), new.join(name));
    }
    assert_eq!(listed(&library).len(), 3, "none is there twice");
    assert_eq!(library.clips_in_trash().unwrap()[0].id, ids[2], "what was deleted stays deleted");
    assert!(picture_for(&new, &new.join("c.mp4")).exists(), "its picture came along");
}

#[test]
fn a_clip_that_was_copied_first_is_there_once_when_the_old_one_is_gone() {
    let dir = TestDir::new("copied_folder");
    let (old, new) = (dir.join("old"), dir.join("new"));
    let library = memory();
    put(&old.join("a.mp4"), b"clip");
    library.sync_folder(&old, Layout::Together).unwrap();
    put(&new.join("a.mp4"), b"clip");
    // Of the same name, but another clip.
    put(&old.join("b.mp4"), b"one");
    library.sync_folder(&old, Layout::Together).unwrap();
    put(&new.join("b.mp4"), b"another");
    library.sync_folder(&new, Layout::Together).unwrap();
    assert_eq!(listed(&library).len(), 4, "both are there");

    let files = || listed(&library).into_iter().map(|(file, ..)| PathBuf::from(file)).collect::<Vec<_>>();
    fs::remove_file(old.join("a.mp4")).unwrap();
    library.sync_folder(&new, Layout::Together).unwrap();
    assert_eq!(files(), [new.join("a.mp4"), new.join("b.mp4"), old.join("b.mp4")]);
    fs::remove_dir_all(&old).unwrap();
    library.sync_folder(&new, Layout::Together).unwrap();
    assert_eq!(files(), [new.join("a.mp4"), new.join("b.mp4")]);
}

/// OBS records into the clips folder while the library looks for new clips.
#[test]
fn a_file_is_a_clip_once_it_can_be_read() {
    let dir = TestDir::new("unfinished");
    let root: &Path = &dir;
    let tag = ClipTag { game: "Hades".into(), title: "Ace".into(), favorite: true, ..Default::default() };
    let made = root.join("made.mp4");
    fs::write(&made, in_parts(&[(0, &[100, 20]), (2, &[30; 58])])).unwrap();
    crate::clip_tag::write(&made, &tag).unwrap();
    let whole = fs::read(&made).unwrap();
    fs::remove_file(&made).unwrap();
    let (first, rest) = whole.split_at(whole.len() / 2);
    let mut writer = fs::File::create(root.join("game.mp4")).unwrap();
    writer.write_all(first).unwrap();
    put(&root.join("words.mp4"), b"no video at all");
    let library = memory();
    library.sync_folder(root, Layout::Together).unwrap();
    let game = || library.clip_by_file(&root.join("game.mp4").to_string_lossy()).unwrap().unwrap();
    assert!(!game().is_readable(), "it has no length yet");
    let clips = || library.listed_clips().unwrap().into_iter().map(|clip| clip.title).collect::<Vec<_>>();
    // Nor does the limit count them, and it deletes none of them.
    let limit = || library.look_for_room(root, &[]).map(|(used, found)| (used, found.len(), library.used_bytes(root))).unwrap();
    assert!(clips().is_empty() && limit() == (0, 0, 0) && library.found_files().unwrap().len() == 2);

    let mut seen = Unread::new();
    assert_eq!(library.read_finished(root, &mut seen), Ok(0));
    assert_eq!(seen.len(), 1, "the words were read, and are not read again");
    writer.write_all(rest).unwrap();
    assert_eq!(library.read_finished(root, &mut seen), Ok(0), "it may go on");
    drop(writer);
    assert_eq!(library.read_finished(root, &mut seen), Ok(1));
    let clip = game();
    assert_eq!((clip.secs, clip.width, clip.fps, clip.bytes), (1.0, 640, 60, whole.len() as u64));
    // It was made by Rewarp on another PC and was being copied here.
    assert_eq!((clip.title.as_str(), clip.game.as_str(), clip.favorite), ("Ace", "Hades", true));
    assert_eq!((clips(), limit().0, limit().2), (vec!["Ace".to_owned()], clip.bytes, clip.bytes));
    assert_eq!(library.read_finished(root, &mut seen), Ok(0));
    let words = library.clip_by_file(&root.join("words.mp4").to_string_lossy()).unwrap().unwrap().id;
    library.throw_away(words, 5).unwrap();
    assert!(library.used_bytes(root) > clip.bytes, "somebody deleted it, so it goes with the Trash");
}

/// It would be deleted for good a few days later, in the place it was put.
#[test]
fn a_deleted_clip_that_somebody_moves_is_wanted_again() {
    let dir = TestDir::new("moved_from_trash");
    let root: &Path = &dir;
    let library = memory();
    for name in ["Hades/a.mp4", "Hades/b.mp4", "Hades/c.mp4"] {
        put(&root.join(name), name.as_bytes());
    }
    library.sync_folder(root, Layout::ByGame).unwrap();
    for clip in library.found_files().unwrap() {
        library.write_tag(clip.id).unwrap();
        library.throw_away(clip.id, 50).unwrap();
    }
    fs::create_dir_all(root.join("Keep")).unwrap();
    for (old, new) in [("Hades/a.mp4", "Keep/a.mp4"), ("Hades/b.mp4", "Hades/good one.mp4"), ("Hades/c.mp4", "c.mp4")] {
        fs::rename(root.join(old), root.join(new)).unwrap();
    }
    library.sync_folder(root, Layout::ByGame).unwrap();
    assert!(library.clips_in_trash().unwrap().is_empty());
    let mut left: Vec<_> = library.found_files().unwrap().into_iter().map(|c| c.file).collect();
    left.sort();
    let wanted = [root.join("Hades/good one.mp4"), root.join("Keep/a.mp4"), root.join("c.mp4")];
    assert!(left.iter().zip(&wanted).all(|(a, b)| Path::new(a) == b) && left.len() == 3, "{left:?}");
}

/// Somebody takes files out of the clips folder and then uses their new folder.
#[test]
fn a_deleted_clip_comes_along_only_with_the_whole_folder() {
    let dir = TestDir::new("taken_along");
    let old = dir.join("old");
    let library = memory();
    for (name, is_deleted) in [("a.mp4", true), ("b.mp4", false), ("c.mp4", true), ("d.mp4", false), ("e.mp4", true)] {
        let file = old.join("Hades").join(name);
        put(&file, name.as_bytes());
        let clip = library.add_clip(&file, &old, name, "Hades", &meta(1920, 1080), 5).unwrap();
        if is_deleted {
            library.throw_away(clip.id, 50).unwrap();
        }
    }
    let cases = [
        ("alone", vec!["a.mp4"], false),
        ("with another, while there are more in the old folder", vec!["b.mp4", "c.mp4"], false),
        ("with the last ones", vec!["d.mp4", "e.mp4"], true),
    ];
    for (case, names, is_deleted) in cases {
        let new = dir.join(case).join("Hades");
        fs::create_dir_all(&new).unwrap();
        for name in &names {
            fs::rename(old.join("Hades").join(name), new.join(name)).unwrap();
        }
        library.sync_folder(&dir.join(case), Layout::ByGame).unwrap();
        let taken = new.join(names.last().unwrap());
        let in_trash = library.clips_in_trash().unwrap().iter().any(|clip| Path::new(&clip.file) == taken);
        let on_list = library.found_files().unwrap().iter().any(|clip| Path::new(&clip.file) == taken);
        assert_eq!((in_trash, on_list), (is_deleted, !is_deleted), "{case}");
    }
}

#[test]
fn another_video_at_the_place_of_a_deleted_clip_is_a_new_one() {
    let dir = TestDir::new("replaced");
    let root: &Path = &dir;
    let library = memory();
    let file = root.join("a.mp4");
    put(&file, b"clip");
    library.sync_folder(root, Layout::Together).unwrap();
    let deleted = library.clips("", []).unwrap()[0].id;
    library.throw_away(deleted, 50).unwrap();
    library.sync_folder(root, Layout::Together).unwrap();
    assert_eq!(library.clips_in_trash().unwrap().len(), 1, "it is the clip");

    put(&file, b"another video");
    library.sync_folder(root, Layout::Together).unwrap();
    assert!(library.clips_in_trash().unwrap().is_empty());
    assert_eq!(listed(&library).len(), 1);
}

#[test]
fn the_list_changed_when_a_clip_has_another_place() {
    let dir = TestDir::new("moved_told");
    let root: &Path = &dir;
    let library = memory();
    put(&root.join("Hades/a.mp4"), b"clip");
    library.sync_folder(root, Layout::ByGame).unwrap();
    let look = || library.prune_missing(root, Layout::ByGame, None).unwrap();
    assert_eq!((look().gone, look().moved), (0, 0));
    fs::create_dir_all(root.join("Quake")).unwrap();
    fs::rename(root.join("Hades/a.mp4"), root.join("Quake/a.mp4")).unwrap();
    let seen = look();
    assert_eq!((seen.gone, seen.moved), (0, 1));
    assert!(Path::new(&library.found_files().unwrap()[0].file) == root.join("Quake/a.mp4"));
}

/// The clips folder was another one once. What is left of it on the list goes
/// with its files, but not with a drive that is only unplugged.
#[test]
fn clips_from_an_earlier_folder_go_with_their_files() {
    let dir = TestDir::new("earlier_folder");
    let (before, root) = (dir.join("before"), dir.join("now"));
    let library = memory();
    put(&before.join("a.mp4"), b"one");
    put(&before.join("b.mp4"), b"another");
    put(&root.join("c.mp4"), b"the third");
    library.sync_folder(&before, Layout::Together).unwrap();
    let unplugged = ('D'..='Z').map(|d| PathBuf::from(format!(r"{d}:\"))).find(|d| !d.exists()).unwrap();
    library.add_clip(&unplugged.join("Clips").join("d.mp4"), &before, "d", "Hades", &meta(1920, 1080), 5).unwrap();
    let titles = || listed(&library).into_iter().map(|(_, title, _)| title).collect::<HashSet<_>>();
    let are = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<HashSet<_>>();

    library.sync_folder(&root, Layout::Together).unwrap();
    assert_eq!(titles(), are(&["a", "b", "c", "d"]));
    fs::remove_file(before.join("a.mp4")).unwrap();
    // Asked for all the time, this leaves them alone.
    library.prune_missing(&root, Layout::Together, Some(&mut HashSet::new())).unwrap();
    assert_eq!(titles().len(), 4);
    library.sync_folder(&root, Layout::Together).unwrap();
    assert_eq!(titles(), are(&["b", "c", "d"]));
    fs::remove_dir_all(&before).unwrap();
    library.sync_folder(&root, Layout::Together).unwrap();
    assert_eq!(titles(), are(&["c", "d"]));
}

#[test]
fn pictures_of_other_programs_stay() {
    let dir = TestDir::new("foreign_pictures");
    let pictures = dir.join(PICTURES);
    fs::create_dir_all(&pictures).unwrap();
    let own = ["a_036a66bc.jpg", "a_036a66bc_v2.jpg", "An ace_036a66bc_v3.jpg", "An ace_03616675_v3.jpg"];
    let others = ["1000004321.jpg", "holiday.jpg", "holiday_20261225.jpg", "holiday_2024_v3.jpg", "a_036a66bc_v3.png", ".nomedia"];
    for name in own.iter().chain(&others) {
        fs::write(pictures.join(name), "picture").unwrap();
    }
    memory().sync_folder(&dir, Layout::Together).unwrap();
    assert!(own.iter().all(|name| !pictures.join(name).exists()));
    assert!(others.iter().all(|name| pictures.join(name).exists()));
}

#[test]
fn a_deleted_clip_is_not_put_back_from_a_copy() {
    let dir = TestDir::new("trash_aside");
    let root: &Path = &dir;
    let library = memory();
    let file = root.join("a.mp4");
    put(&file, b"clip");
    library.sync_folder(root, Layout::Together).unwrap();
    library.throw_away(library.clips("", []).unwrap()[0].id, 50).unwrap();
    fs::rename(&file, root.join("a.mp4.bak")).unwrap();
    library.sync_folder(root, Layout::Together).unwrap();
    assert!(root.join("a.mp4.bak").exists() && !file.exists() && listed(&library).is_empty());
}

#[test]
fn a_clip_whose_edit_was_cut_off_is_back() {
    let dir = TestDir::new("aside");
    let root: &Path = &dir;
    let library = memory();
    let file = root.join("a.mp4");
    put(&file, b"clip");
    library.sync_folder(root, Layout::Together).unwrap();
    let (id, clip) = (library.clips("", []).unwrap()[0].id, fs::read(&file).unwrap());
    // One that could not be deleted long ago, and the clip itself.
    fs::write(root.join("a.mp4.bak"), b"older").unwrap();
    fs::rename(&file, root.join("a.mp4.bak2")).unwrap();
    library.sync_folder(root, Layout::Together).unwrap();
    assert_eq!(library.clips("", []).unwrap()[0].id, id);
    assert_eq!(fs::read(&file).unwrap(), clip);
    assert!(root.join("a.mp4.bak").exists() && !root.join("a.mp4.bak2").exists());
}

#[test]
fn a_clip_sorted_in_the_explorer_is_sorted_in_the_app() {
    let dir = TestDir::new("sorted_outside");
    let root: &Path = &dir;
    let library = memory();
    for name in ["Best/valorant ace.mp4", "loose.mp4", "Hades/c.mp4"] {
        put(&root.join(name), name.as_bytes());
    }
    library.sync_folder(root, Layout::AsInApp).unwrap();
    let find = |title: &str| library.clips("WHERE title = ?1", [title]).unwrap().pop().unwrap();
    let place = |title: &str| (find(title).game, find(title).collection);
    assert_eq!(place("valorant ace"), ("Valorant".into(), Some("Best".into())));
    assert_eq!(place("loose"), ("Desktop".into(), None));

    // Put into another folder and given another name: still the same clips.
    let (ace, loose) = (find("valorant ace").id, find("loose").id);
    library.write_tag(loose).unwrap();
    fs::create_dir_all(root.join("Aces").join("Old")).unwrap();
    fs::rename(root.join("Best/valorant ace.mp4"), root.join("Aces/Old/valorant ace.mp4")).unwrap();
    fs::rename(root.join("loose.mp4"), root.join("renamed.mp4")).unwrap();
    library.sync_folder(root, Layout::AsInApp).unwrap();
    assert_eq!((find("valorant ace").id, find("loose").id), (ace, loose));
    assert_eq!(place("valorant ace").1.as_deref(), Some("Aces/Old"));
    assert!(find("loose").file.ends_with("renamed.mp4"));
    assert_eq!(listed(&library).len(), 3);
}

#[test]
fn from_a_library_sorted_by_game_the_folders_of_the_app_are_kept() {
    let dir = TestDir::new("sorted_by_game");
    let root: &Path = &dir;
    let file = root.join("Hades").join("a.mp4");
    put(&file, b"clip");
    let tag = crate::clip_tag::ClipTag { game: "Hades".into(), title: "Ace".into(), collection: Some("Aces".into()), blurred: true, ..Default::default() };
    crate::clip_tag::write(&file, &tag).unwrap();
    let library = memory();
    library.sync_folder(root, Layout::AsInApp).unwrap();
    let found = library.found_files().unwrap().remove(0);
    assert_eq!((found.collection.as_deref(), found.blurred), (Some("Aces"), true));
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
    let clip = library.add_clip(&hidden.join("a.mp4"), root, "a", "Hades", &meta(1920, 1080), 5).unwrap();
    library.bring_out_recordings(root);
    // The name was taken, and the clip that has it is not touched.
    let moved = library.clip_by_id(clip.id).unwrap().unwrap();
    assert_eq!(Path::new(&moved.file), root.join("Hades").join("a_2.mp4"));
    assert!(["a.mp4", "a_2.mp4", "b.mp4"].iter().all(|f| root.join("Hades").join(f).is_file()));
    let left: Vec<_> = videos_below(&crate::recorder::recording_folder(root));
    assert!(left.is_empty() && !root.join(".rewarp").exists());
}
