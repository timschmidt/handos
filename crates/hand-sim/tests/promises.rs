//! What a page promises happens, on a device with nothing invented: each test
//! goes through the screens, as its owner does.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Sim, Unit, audio_model, start_unit};
use hand_sim::script;

fn boot(disk: &Disk) -> Sim<Unit> {
    let mut s = Sim::new(start_unit(disk.clone(), Vec::new(), audio_model).unwrap());
    s.started();
    // The first page of a new device asks where it is.
    s.stage.open(Id::Launcher, 0);
    s
}

fn play(s: &mut Sim<Unit>, script: &str) {
    script::run(s, script, 1).unwrap();
}

#[test]
fn a_row_opens_its_choice_wherever_it_is_touched() {
    let mut s = boot(&Disk::new());
    for x in [20, 90, 225] {
        play(&mut s, &format!("open calendar; tap 30 303; type Run; tap {x} 133; wait 300; key down; key enter"));
        let id = s.stage.sys.event(20_811, 0).unwrap().id;
        assert_eq!(s.stage.sys.times(id).unwrap().repeat, Repeat::Daily, "{x}");
        s.stage.sys.trash(Record::Event, id);
    }
}
