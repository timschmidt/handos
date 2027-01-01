//! The apps in Rune: their texts, versions, and what the launcher shows of them.
use super::device::{Part, word};
use crate::unit::System;
use crate::{Dice, Sum};
use hand_apps::services::Programs as _;
use hand_system::rune::Arrival;

pub struct Programs;

/// Name, category and lines, and the lines of its versions.
type One = (String, u8, u32, Vec<u32>, Sum);

/// What the owner has, and the app that waits for their answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Apps {
    all: Vec<(u32, One)>,
    parcel: Option<(u32, u32)>,
}

impl Apps {
    fn of(&mut self, id: u32) -> &mut One {
        &mut self.all.iter_mut().find(|p| p.0 == id).expect("it is there").1
    }
}

impl Part for Programs {
    type State = Apps;
    /// The organiser has its own way to say so.
    const TELLS: bool = false;

    fn act(sys: &mut System<'_>, dice: &mut Dice, now: &Self::State, seen: &mut Vec<Self::State>) -> bool {
        let some = now.all.get(dice.below(now.all.len())).map(|p| p.0);
        let n = now.all.len();
        match (dice.below(12), some) {
            (0, Some(id)) if n > 2 => sys.trash_program(id),
            (1, Some(id)) if n < 6 => _ = sys.duplicate_program(id),
            (2, Some(id)) => sys.dress_program(id, &word::<12>(dice), None, dice.below(8) as u8),
            (3..7, Some(id)) => {
                // Somebody types.
                assert!(sys.edit_program(id));
                let text = source(dice);
                sys.workshop(&mut |w| {
                    assert!({
                        w.ed.select_all();
                        w.ed.insert(&text).is_ok()
                    })
                });
            }
            (7, Some(id)) if (1..7).contains(&now.clone().of(id).3.len()) => {
                // First the present text becomes a version.
                let mut way = now.clone();
                let p = way.of(id);
                p.3.insert(0, p.2);
                seen.push(way);
                sys.restore_version(id, 0);
            }
            (8 | 9, _) if now.parcel.is_none() => {
                let text = source(dice);
                let new = Arrival {
                    name: ["Tides", "Moon"][dice.below(2)],
                    source: &text,
                    from: Some(("somebody", "by mesh")),
                    package: ["tides.example.org", ""][dice.below(2)],
                    ..Arrival::default()
                };
                sys.receive_program(&new);
            }
            (8..11, _) if let Some((_, lines)) = now.parcel => {
                if let Some(former) = sys.parcel().and_then(|p| p.former).map(|f| f.id) {
                    // A newer one: the old text becomes a version, then the new one takes its place. Until all of it
                    // is done the owner is asked again.
                    let mut way = now.clone();
                    let p = way.of(former);
                    if p.3.len() > 6 {
                        return true;
                    }
                    p.3.insert(0, p.2);
                    seen.push(way.clone());
                    (way.of(former).2, way.of(former).4) = (lines, self::text(sys, now.parcel.map_or(0, |p| p.0)));
                    seen.push(way);
                }
                sys.keep_parcel(dice.below(4) > 0);
            }
            _ if n < 6 => {
                let text = source(dice);
                _ = sys.create_program(&word::<12>(dice), &text);
            }
            _ => {}
        }
        true
    }

    fn look(sys: &mut System<'_>) -> Result<Self::State, String> {
        let mut all = Vec::new();
        for p in (0..sys.programs()).filter_map(|i| sys.program(i)).collect::<Vec<_>>() {
            let versions: Vec<u32> = (0..).map_while(|i| sys.version_of(p.id, i)).map(|v| v.1).collect();
            let text = text(sys, p.id);
            if text == Sum::of("") {
                return Err(format!("{} has no text", p.name));
            }
            all.push((p.id, (p.name.to_string(), p.category, p.lines, versions, text)));
        }
        all.sort();
        let parcel = sys.parcel().map(|p| p.id);
        Ok(Apps { all, parcel: parcel.and_then(|id| Some((id, sys.program_by(id)?.lines))) })
    }
}

fn source(dice: &mut Dice) -> String {
    (0..1 + dice.below(60)).map(|_| format!("// {}\n", &*word::<30>(dice))).collect()
}

fn text(sys: &mut System<'_>, id: u32) -> Sum {
    let mut text = String::new();
    if sys.edit_program(id) {
        sys.workshop(&mut |w| text = w.ed.text().parts(0..w.ed.text().len()).concat());
    }
    Sum::of(text)
}
