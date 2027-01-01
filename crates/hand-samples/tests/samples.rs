//! What is packed is what the folder `apps` has.

use hand_samples::{LONGEST, ROOM, SAMPLES};
use std::path::Path;

fn apps() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps")
}

#[test]
fn each_is_the_one_of_the_folder() {
    let mut room = vec![0xa5; ROOM];
    for s in SAMPLES {
        let name = s.says("id");
        let text = std::fs::read_to_string(apps().join(name).join("main.rn")).unwrap();
        assert!(text.len() < LONGEST);
        assert!(s.text(&mut room) == Some(&text), "{name}: run `cargo xtask samples`");
        assert!(!s.says("name").is_empty() && s.says("nothing").is_empty());
    }
    let folders = std::fs::read_dir(apps()).unwrap().filter(|f| f.as_ref().unwrap().path().is_dir()).count();
    assert_eq!(folders, SAMPLES.len(), "one of them is missing here");
    assert!(SAMPLES[0].text(&mut room[..1000]).is_none());
}
