//! Pictures and scripts, from the outside.
use hand_apps::scenes::Stage;
use hand_sim::machine::Sim;
use hand_sim::{pixels, save_png, script};

#[test]
fn a_saved_picture_holds_the_frame() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join("two.png");
    let mut s = Stage::new();
    let frame = *s.frame();
    save_png(&frame, 2, &path).unwrap();
    let mut d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut buf).unwrap();
    assert_eq!((i.width, i.height), (480, 640));
    let small: Vec<bool> = pixels(&frame).collect();
    for (i, p) in buf.iter().enumerate() {
        assert_eq!(*p == 255, small[i / 480 / 2 * 240 + i % 480 / 2]);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_script_reaches_the_same_screen_as_the_scene() {
    let mut a = Sim::fake();
    script::run(&mut a, "open wifi; tap 80 205; type cold-boots-7", 1).unwrap();
    let mut b = Stage::new();
    assert!(b.play("17-wifi"));
    assert!(a.stage.frame() == b.frame());
}

#[test]
fn mistakes_in_a_script_are_explained() {
    for (text, want) in [
        ("tap 1", "tap 1: a number is missing"),
        ("dance", "dance: no such command"),
        ("press sym q9", "q9: no such key cap"),
        ("scene 99", "99: no such scene"),
    ] {
        assert_eq!(script::run(&mut Sim::fake(), text, 1).unwrap_err(), want);
    }
}
