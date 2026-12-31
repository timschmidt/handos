//! The way to a crash: which functions had called each other when the firmware
//! ended itself. Kept as addresses, `tools/where.py` makes names of them.
//!
//! The processor keeps the registers of the last calls in windows and writes
//! them to the stack when it needs the room. Then the four words below the
//! stack pointer of a function are the first registers of its caller: where
//! that one will go on, and its own stack pointer (Xtensa ISA, "Windowed
//! Procedure-Call Protocol").

/// So many addresses are kept.
pub const STEPS: usize = 12;

/// Where the code lies: in the chip's ROM, internal memory and the flash.
const CODE: [core::ops::Range<u32>; 3] = [0x4000_0400..0x4006_0000, 0x4037_0000..0x403e_0000, 0x4200_0000..0x4400_0000];
/// The two highest bits of a return address say how far the window moves.
const REGION: u32 = 0x4000_0000;
/// Every call that comes back is an instruction of three bytes.
const CALL: u32 = 3;

fn code(at: u32) -> Option<u32> {
    CODE.iter().any(|c| c.contains(&at)).then_some(at)
}

/// Set in an address that is not one of a call, see [`trace`].
pub const BROKEN: u32 = 1 << 31;

/// `back` is where the present function returns to, `sp` its stack pointer.
/// `read` gives a word of memory, and `None` where there is none. `keep` gets
/// the address of each call, from the last one on, and says if it wants more.
///
/// An exception or an interrupt on the way puts a frame of its own on the
/// stack, with all registers (`Context` in xtensa-lx-rt). There the address is
/// that of the instruction that failed or was interrupted, with [`BROKEN`].
///
/// A stack can be damaged when this is needed. So it only goes upwards, as all
/// callers lie above, and it ends where an address is not one of code.
pub fn trace(read: impl Fn(u32) -> Option<u32>, mut back: u32, mut sp: u32, mut keep: impl FnMut(u32) -> bool) {
    let word = |at: u32, off: u32| read(at.wrapping_add(off));
    loop {
        // Its address and stack pointer stand there twice: also where those of
        // a caller would be.
        let (pc, below) = (word(sp, 0), word(sp, 12));
        if let (Some(at), Some(before)) = (pc.and_then(code), below)
            && (word(sp, 0u32.wrapping_sub(16)), word(sp, 0u32.wrapping_sub(12))) == (pc, below)
        {
            let Some(a0) = word(sp, 8).filter(|_| keep(at | BROKEN) && before > sp) else { return };
            (back, sp) = (a0, before);
        }
        let Some(at) = code(back & !(3 << 30) | REGION) else { return };
        if !keep(at.wrapping_sub(CALL)) {
            return;
        }
        match (word(sp, 0u32.wrapping_sub(16)), word(sp, 0u32.wrapping_sub(12))) {
            (Some(b), Some(s)) if s > sp => (back, sp) = (b, s),
            _ => return,
        }
    }
}

/// The addresses as `tools/where.py` reads them. Zeros stand for none.
pub struct Way<'a>(pub &'a [u32]);

impl core::fmt::Display for Way<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, a) in self.0.iter().filter(|a| **a != 0).enumerate() {
            let (space, mark) = (if i > 0 { " " } else { "" }, if a & BROKEN != 0 { "!" } else { "" });
            write!(f, "{space}{:08x}{mark}", a & !BROKEN)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, string::ToString, vec::Vec};

    fn run(memory: &HashMap<u32, u32>, back: u32, sp: u32, most: usize) -> Vec<u32> {
        let mut all = Vec::new();
        trace(
            |at| memory.get(&at).copied(),
            back,
            sp,
            |a| {
                all.push(a);
                all.len() < most
            },
        );
        all
    }

    /// What a call leaves below the stack pointer of the function that it called.
    fn save(memory: &mut HashMap<u32, u32>, sp: u32, a0: u32, a1: u32) {
        memory.extend([(sp - 16, a0), (sp - 12, a1), (sp - 8, 0), (sp - 4, 0)]);
    }

    /// Return addresses as `call8` and `call4` leave them, of a thread whose
    /// first function has none.
    fn thread() -> HashMap<u32, u32> {
        let mut m = HashMap::new();
        save(&mut m, 0x3fc9_1000, 0x8201_0003, 0x3fc9_1040);
        save(&mut m, 0x3fc9_1040, 0x4202_0003, 0x3fc9_1100);
        save(&mut m, 0x3fc9_1100, 0, 0x3fc9_1200);
        m
    }

    #[test]
    fn the_calls_of_a_thread() {
        let m = thread();
        let all = [0x4037_7ffd, 0x4201_0000, 0x4202_0000];
        assert_eq!(run(&m, 0x8037_8000, 0x3fc9_1000, STEPS), all);
        assert_eq!(run(&m, 0x8037_8000, 0x3fc9_1000, 2), all[..2]);
    }

    /// A handler works on the stack of the thread that it interrupted.
    #[test]
    fn through_an_exception() {
        let mut m = thread();
        let (frame, handler) = (0x3fc9_0f00, 0x3fc9_0e00);
        // Whatever stood in the first register of the code between them.
        save(&mut m, handler, 0x0006_0023, frame);
        // As `SAVE_CONTEXT` writes it: address and stack pointer, twice.
        save(&mut m, frame, 0x4203_0001, 0x3fc9_1000);
        m.extend([(frame, 0x4203_0001), (frame + 8, 0x8204_0003), (frame + 12, 0x3fc9_1000)]);
        let all = [0x4037_8000, 0x4203_0001 | BROKEN, 0x4204_0000, 0x4201_0000, 0x4202_0000];
        assert_eq!(run(&m, 0x4037_8003, handler, STEPS), all);
    }

    #[test]
    fn what_is_written() {
        assert_eq!(Way(&[0x4037_7ffd, 0x4203_0001 | BROKEN, 0]).to_string(), "40377ffd 42030001!");
        assert_eq!(Way(&[0; STEPS]).to_string(), "");
    }

    /// The address that is known without the stack is always there.
    #[test]
    fn a_stack_in_a_circle() {
        let mut m = thread();
        save(&mut m, 0x3fc9_1040, 0x4202_0003, 0x3fc9_1000);
        assert_eq!(run(&m, 0x8037_8000, 0x3fc9_1000, STEPS), [0x4037_7ffd, 0x4201_0000]);
        assert_eq!(run(&HashMap::new(), 0x8037_8000, 0x3fc9_1000, STEPS), [0x4037_7ffd]);
    }

    /// It ends for any memory, and names only places where code can be.
    #[test]
    fn damaged_stacks() {
        let mut seed = 1u32;
        let mut dice = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed >> 8
        };
        for _ in 0..2000 {
            let mut m = thread();
            for _ in 0..4 {
                let at = 0x3fc9_1000 - 16 + dice() % 0x120 / 4 * 4;
                m.insert(
                    at,
                    [dice() << 8, 0x3fc9_1000 + dice() % 0x200, 0x8201_0003, u32::MAX, 0][dice() as usize % 5],
                );
            }
            let all = run(&m, 0x8037_8000, 0x3fc9_1000, STEPS);
            assert!((1..=STEPS).contains(&all.len()));
            assert!(all.iter().all(|&a| code(a & !BROKEN).or(code(a + CALL)).is_some()));
        }
        assert!(run(&HashMap::new(), 0, 0, STEPS).is_empty());
        assert!(run(&HashMap::new(), u32::MAX, u32::MAX, STEPS).is_empty());
    }
}
