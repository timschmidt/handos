//! The last words of a firmware that crashed. It is no power cut that may come in between, as that takes the whole
//! memory, but another reset. One step is one word.
use crate::{Dice, Medium, Tear, Truth};
use hand_trial::words::{ALL, TEXT, pack, unpack};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Default)]
struct Inner {
    words: [u32; ALL],
    steps: u64,
    cut: Option<(u64, Tear)>,
    off: bool,
}

pub struct Memory(Rc<RefCell<Inner>>);

impl Medium for Memory {
    /// A word is there or not.
    const TEARS: &'static [Tear] = &[Tear::None, Tear::Whole];

    fn copy(&self) -> Self {
        Self(Rc::new(RefCell::new(self.0.borrow().clone())))
    }
    fn steps(&self) -> u64 {
        self.0.borrow().steps
    }
    fn cut(&self, at: u64, tear: Tear, _: u64) {
        self.0.borrow_mut().cut = Some((at, tear));
    }
    fn is_off(&self) -> bool {
        self.0.borrow().off
    }
    fn power_on(&self) {
        let mut i = self.0.borrow_mut();
        (i.off, i.cut) = (false, None);
    }
}

pub struct Words;

impl crate::Store for Words {
    type Medium = Memory;
    type State = Option<String>;

    fn begin(_: &mut Dice) -> (Self, Memory, Option<String>) {
        (Self, Memory(Rc::default()), None)
    }

    fn work(&mut self, m: &Memory, dice: &mut Dice, truth: &mut Truth<Option<String>>) {
        for _ in 0..4 {
            let text: String = (0..dice.below(50)).map(|_| ['a', ' ', 'ä', '€', '\u{1f980}'][dice.below(5)]).collect();
            // The old text goes first.
            truth.begins(None);
            truth.begins(Some(text[..text.floor_char_boundary(TEXT * 4)].into()));
            for (at, w) in pack(&text) {
                let i = &mut *m.0.borrow_mut();
                i.steps += 1;
                let tear = i.cut.filter(|c| c.0 == i.steps).map(|c| c.1);
                if tear != Some(Tear::None) {
                    i.words[at] = w;
                }
                if tear.is_some() {
                    i.off = true;
                    return;
                }
            }
            truth.done();
        }
    }

    fn read(&mut self, m: &Memory) -> Result<Option<String>, String> {
        Ok(unpack(&m.0.borrow().words, &mut [0; TEXT * 4]).map(str::to_owned))
    }
}
