//! Tests of what an edit does that need no picture: volumes, places, playing.

use super::*;

fn media(path: &str, secs: f64) -> Media {
    Media { secs, fps: 60, still: false, ..Media::picture(path.to_owned(), path.to_owned(), 1920, 1080) }
}

/// Two videos, 10 and 6 seconds long.
fn project() -> Project {
    let mut p = Project::new(media("a", 10.0));
    p.add_media(media("b", 6.0), 1);
    p
}

#[test]
fn the_volume_from_before_comes_back() {
    let mut p = project();
    let part = &mut p.parts[0];
    part.volume = 0.4;
    part.set_sound(1, Some(1.6));
    part.mute(true);
    part.mute(true);
    part.mute_sound(1, true);
    assert_eq!((part.volume, part.sound(1)), (0.0, Some(0.0)));
    // Also after the draft was closed and opened again.
    let mut part: Part = serde_json::from_str(&serde_json::to_string(part).unwrap()).unwrap();
    part.mute(false);
    part.mute_sound(1, false);
    assert_eq!((part.volume, part.sound(1)), (0.4, Some(1.6)));
    // What was pulled to another volume meanwhile keeps that one.
    part.mute(true);
    part.volume = 0.7;
    part.mute(false);
    assert_eq!(part.volume, 0.7);
    part.mute(true);
    part.mute(false);
    assert_eq!(part.volume, 0.7);
    // Pulled down by hand: there is nothing to go back to.
    part.volume = 0.0;
    part.mute(false);
    assert_eq!(part.volume, 1.0);
}

#[test]
fn several_get_their_own_volumes_back() {
    let mut p = project();
    let song = p.add_music("song".into(), "song".into(), 5.0, 0.0);
    let ids = [p.parts[0].id, p.parts[1].id, song];
    p.parts[0].volume = 0.4;
    p.parts[1].mute(true);
    let volumes = |p: &Project| (p.parts[0].volume, p.parts[1].volume, p.music[0].volume);
    p.mute_all(&ids);
    assert_eq!(volumes(&p), (0.0, 0.0, 0.0), "one of them could be heard");
    p.mute_all(&ids);
    assert_eq!(volumes(&p), (0.4, 1.0, 0.5));
}

#[test]
fn muted_sound_that_comes_off_remembers_its_volume() {
    let names = ["Game", "Voice", "Mic"].map(str::to_owned);
    let mut p = project();
    let id = p.parts[0].id;
    let part = p.any_mut(id).unwrap();
    part.volume = 0.5;
    part.set_sound(1, Some(0.4));
    part.mute_sound(1, true);
    part.mute_sound(2, true);
    let volumes = |p: &Project| p.music.iter().map(|m| (m.volume * 100.0).round() as u32).collect::<Vec<_>>();
    let all_on = |p: &mut Project| {
        p.music.iter_mut().for_each(|m| m.mute(false));
        volumes(p)
    };
    let mut off = p.clone();
    off.detach_sound(id, &names, None).unwrap();
    assert_eq!((volumes(&off), all_on(&mut off)), (vec![50, 0, 0], vec![50, 20, 50]));
    // The whole clip was silent as well.
    p.any_mut(id).unwrap().mute(true);
    p.detach_sound(id, &names, None).unwrap();
    assert_eq!((volumes(&p), all_on(&mut p)), (vec![0, 0, 0], vec![50, 20, 50]));
}

#[test]
fn a_new_video_goes_behind_the_one_being_looked_at() {
    let mut p = project();
    assert_eq!([0.0, 3.0, 10.0, 12.0, 16.0].map(|t| p.place_for_new(t)), [1, 1, 1, 2, 2]);
    // A layer goes on for longer than the main track.
    p.add_layer(media("c", 9.0), 12.0, 1);
    assert_eq!((p.total(), p.place_for_new(20.0)), (21.0, 2), "not to the very front");
    assert_eq!(Project { parts: Vec::new(), ..p }.place_for_new(3.0), 0);
}

#[test]
fn text_plays_without_a_video() {
    let empty = Project { parts: Vec::new(), ..project() };
    let mut text = empty.clone();
    text.add_title("hi", 0.0);
    assert!(text.total() > 0.0 && !empty.same_playback(&text), "the player has to learn of it");
    // Over a video it is only drawn.
    let mut over = project();
    over.add_title("hi", 0.0);
    assert!(over.same_playback(&project()));
}
