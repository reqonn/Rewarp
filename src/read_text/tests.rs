use super::*;

fn read(text: &str, sure: f32) -> Read {
    Read { text: text.into(), sure }
}

#[test]
fn signs_are_read_from_their_list() {
    let list = "PostProcess:\n  name: x\n  character_dict:\n  - '!'\n  - ''''\n  - \"\\\"\"\n  - \"\\u3000\"\n  - \"\\U0001F600\"\n  - A\nEnd: 1\n";
    assert_eq!(signs_in(list), ["!", "'", "\"", "\u{3000}", "\u{1F600}", "A"]);
}

#[test]
fn arabic_is_turned_but_not_its_numbers() {
    assert_eq!(turned("12 ملاع"), "عالم 12");
    assert_eq!(turned("(ملاع)"), "(عالم)");
    assert_eq!(turned("ملاع"), "عالم");
}

#[test]
fn what_leaves_out_letters_loses() {
    // Russian for one that only knows its commas.
    let all = [read(" : , ,", 0.98), read("Привет, как дела", 0.95), read("NpNBeT, KaK Aena", 0.7)];
    assert_eq!(best_of(&all), 1);
    assert!(is_doubtful(&all[0], (300, 20)) && !is_doubtful(&read("Hello there you", 0.99), (150, 20)));
    assert_eq!(best_of(&[read("Hello", 0.985), read("Hello", 0.995)]), 0);
}

#[test]
fn rows_are_put_in_order_without_icons() {
    let at = |x: f32, y: f32, text: &str, sure: f32| ([x, y, x + 50.0, y + 20.0], read(text, sure));
    let lines = vec![at(200.0, 3.0, "right", 0.9), at(0.0, 40.0, "below", 0.9), at(0.0, 0.0, "left", 0.9), at(400.0, 0.0, "巴", 0.94), at(500.0, 0.0, "Q", 0.4), at(300.0, 41.0, "7", 0.99)];
    assert_eq!(put_together(lines), "left  right\r\nbelow  7");
}

#[test]
fn points_beside_each_other_are_one_place() {
    let mut points = vec![0.0; 20 * 6];
    for (x, y) in (2..8).flat_map(|x| [(x, 1), (x, 2)]).chain((12..18).flat_map(|x| [(x, 4), (x, 5)])) {
        points[y * 20 + x] = 0.9;
    }
    points[0] = 0.9; // a speck
    assert_eq!(islands(&points, 20), [[2.0, 1.0, 8.0, 3.0], [12.0, 4.0, 18.0, 6.0]]);
}

/// `REWARP_TEXT_DIR=<models> REWARP_PICTURE=<png>`: prints what is read.
#[test]
#[ignore = "needs the models and a picture"]
fn looks() {
    let var = |name: &str| std::env::var(name).unwrap();
    let picture = image::open(var("REWARP_PICTURE")).unwrap().into_rgb8();
    let start = std::time::Instant::now();
    let text = in_folder(Path::new(&var("REWARP_TEXT_DIR")), &picture);
    println!("{:?}\n{}", start.elapsed(), text.flatten().unwrap_or_default());
}
