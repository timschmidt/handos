//! All of Rune's memory on the device: 2 MB that have to hold the language,
//! the compiler at work, and then the app.
//!
//! The language alone is 13,000 pieces, nearly all of them of 128 bytes at
//! most, and a few tables that take half of it. An ordinary allocator needs 16
//! bytes more for each piece, and what the compiler gives back leaves holes.
//! So there are three kinds here:
//!
//! - **Small ones** live in pages by their size, without a byte of their own.
//!   The pages are at the upper end.
//! - **Large ones** are in a table, each at the lowest place that is long
//!   enough. Lists of Rune grow to twice their size and lie there twice meanwhile.
//! - **Those in between** are with [`rlsf`]. It gets one long part at the lower
//!   end, which is nearly always enough; what it gets later, it keeps.

use core::alloc::Layout;
use core::fmt;
use core::ptr::{self, NonNull};
use rlsf::Tlsf;

/// What `rlsf` counts in, and the least that it takes for a piece.
const GRAIN: usize = 4 * size_of::<usize>();

/// A page of small pieces, at a multiple of its size.
const PAGE: usize = 2048;
/// Sizes of small pieces go in steps of this, which is also their alignment.
const STEP: usize = 8;
const SMALL: usize = 128;
const CLASSES: usize = SMALL / STEP;
/// In [`Page::class`]: an empty one.
const EMPTY: u16 = CLASSES as u16;

/// From here on a piece is a large one.
const LARGE: usize = 8 * 1024;
/// So many of them, and parts, at the same time. Beyond that they go to `rlsf`.
const PIECES: usize = 64;
/// What `rlsf` gets at the start, and later at a time.
const FIRST: usize = 240 * 1024;
const PART: usize = 16 * 1024;

/// The beginning of a page. Places in it are counted from there, and 0 is none.
#[repr(C, align(8))]
struct Page {
    /// Others with room for the same size.
    next: *mut Page,
    former: *mut Page,
    /// A piece that was given back. It begins with the place of the next.
    free: u16,
    /// From here on nothing was ever taken.
    fresh: u16,
    used: u16,
    class: u16,
}

/// The memory of one thread. Its functions are never copied to where they are
/// called: there are hundreds of such places, and it made the image 30 KB larger.
pub struct Heap {
    middle: Tlsf<'static, u32, u32, 20, 32>,
    begin: usize,
    /// The first page. Large ones end before it.
    high: usize,
    end: usize,
    /// Where large pieces and parts begin, and their bytes, upwards.
    table: [(usize, usize); PIECES],
    count: usize,
    /// Bytes in the table.
    large: usize,
    /// Bytes that `rlsf` has, and those of them that are taken.
    parts: usize,
    taken: usize,
    /// Pages with room, by the size of their pieces, and at last the empty ones.
    pages: [*mut Page; CLASSES + 1],
    /// Empty ones that are not at the border.
    empty: usize,
}

impl fmt::Debug for Heap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Heap").field("bytes", &(self.end - self.begin)).field("free", &self.free()).finish()
    }
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

/// Which pages a piece belongs to, if it is a small one.
fn class(l: Layout) -> Option<usize> {
    (l.size() <= SMALL && l.align() <= STEP).then(|| l.size().saturating_sub(1) / STEP)
}

fn is_large(l: Layout) -> bool {
    l.size() >= LARGE && l.align() <= GRAIN
}

impl Heap {
    /// Without any memory.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            middle: Tlsf::new(),
            begin: 0,
            high: 0,
            end: 0,
            table: [(0, 0); PIECES],
            count: 0,
            large: 0,
            parts: 0,
            taken: 0,
            pages: [ptr::null_mut(); CLASSES + 1],
            empty: 0,
        }
    }

    /// Gives it its block.
    ///
    /// # Safety
    ///
    /// Once, before anything else. The block belongs to this heap from now on.
    pub unsafe fn start(&mut self, block: *mut u8, bytes: usize) {
        let begin = (block as usize).next_multiple_of(GRAIN);
        let end = (block as usize + bytes) / PAGE * PAGE;
        if end > begin {
            (self.begin, self.high, self.end) = (begin, end, end);
            // SAFETY: the caller's promise.
            unsafe { self.part(FIRST.min((end - begin) / 8)) };
        }
    }

    /// Bytes that are not taken. One piece of this size there need not be.
    #[must_use]
    pub fn free(&self) -> usize {
        self.high - self.begin - self.large + self.parts - self.taken + self.empty * PAGE
    }

    /// Takes a piece, or returns null if there is no room for it.
    ///
    /// # Safety
    ///
    /// As [`GlobalAlloc::alloc`](core::alloc::GlobalAlloc::alloc).
    #[inline(never)]
    pub unsafe fn take(&mut self, l: Layout) -> *mut u8 {
        unsafe {
            let p = if let Some(class) = class(l) {
                self.take_small(class)
            } else if is_large(l) {
                self.take_large(l.size())
            } else {
                ptr::null_mut()
            };
            if p.is_null() { self.take_middle(l) } else { p }
        }
    }

    /// Gives a piece back.
    ///
    /// # Safety
    ///
    /// As [`GlobalAlloc::dealloc`](core::alloc::GlobalAlloc::dealloc).
    #[inline(never)]
    pub unsafe fn give(&mut self, p: *mut u8, l: Layout) {
        unsafe {
            if p as usize >= self.high {
                self.give_small(p);
            } else if let Some(i) = self.find(p, l) {
                self.remove(i);
            } else {
                self.taken -= cost(l);
                self.middle.deallocate(NonNull::new_unchecked(p), l.align());
            }
        }
    }

    /// Changes the size of a piece, and perhaps its place.
    ///
    /// # Safety
    ///
    /// As [`GlobalAlloc::realloc`](core::alloc::GlobalAlloc::realloc).
    #[inline(never)]
    pub unsafe fn change(&mut self, p: *mut u8, old: Layout, bytes: usize) -> *mut u8 {
        unsafe {
            let new = Layout::from_size_align_unchecked(bytes, old.align());
            if p as usize >= self.high {
                if class(new) == Some((*page_of(p)).class.into()) {
                    return p;
                }
            } else if let Some(i) = self.find(p, old) {
                if is_large(new) {
                    return self.change_large(i, bytes);
                }
            } else if !is_large(new) {
                let here = NonNull::new_unchecked(p);
                let mut to = self.middle.reallocate(here, new);
                if to.is_none() && self.part_for(new) {
                    to = self.middle.reallocate(here, new);
                }
                let Some(to) = to else { return ptr::null_mut() };
                self.taken = self.taken + cost(new) - cost(old);
                return to.as_ptr();
            }
            // It becomes one of another kind.
            let to = self.take(new);
            if !to.is_null() {
                ptr::copy_nonoverlapping(p, to, old.size().min(bytes));
                self.give(p, old);
            }
            to
        }
    }

    // -- large pieces --

    /// Where one is in the table.
    fn find(&self, p: *mut u8, l: Layout) -> Option<usize> {
        // A part can begin where nothing else does: `rlsf` needs its first words.
        if is_large(l) { self.table[..self.count].binary_search_by_key(&(p as usize), |t| t.0).ok() } else { None }
    }

    /// The lowest place for so many bytes, and the index that it will have, as
    /// if the piece at `but` were not there.
    fn place(&self, bytes: usize, but: usize) -> Option<(usize, usize)> {
        let (mut at, mut index) = (self.begin, 0);
        for (i, &(start, size)) in self.table[..self.count].iter().enumerate() {
            if i == but {
                continue;
            }
            if start - at >= bytes {
                return Some((at, index));
            }
            at = start + size;
            index += 1;
        }
        (self.high - at >= bytes).then_some((at, index))
    }

    fn insert(&mut self, i: usize, at: usize, bytes: usize) {
        self.table.copy_within(i..self.count, i + 1);
        self.table[i] = (at, bytes);
        self.count += 1;
        self.large += bytes;
    }

    fn remove(&mut self, i: usize) {
        self.large -= self.table[i].1;
        self.table.copy_within(i + 1..self.count, i);
        self.count -= 1;
    }

    fn take_large(&mut self, bytes: usize) -> *mut u8 {
        let Some(bytes) = bytes.checked_next_multiple_of(GRAIN) else { return ptr::null_mut() };
        match self.place(bytes, PIECES) {
            Some((at, i)) if self.count < PIECES => {
                self.insert(i, at, bytes);
                at as *mut u8
            }
            _ => ptr::null_mut(),
        }
    }

    unsafe fn change_large(&mut self, i: usize, bytes: usize) -> *mut u8 {
        let (from, before) = self.table[i];
        let Some(bytes) = bytes.checked_next_multiple_of(GRAIN) else { return ptr::null_mut() };
        let (at, to) = if bytes <= before {
            (from, i)
        } else {
            let Some(place) = self.place(bytes, i) else { return ptr::null_mut() };
            place
        };
        self.remove(i);
        self.insert(to, at, bytes);
        // SAFETY: both lie where nothing else is, and may overlap.
        unsafe { ptr::copy(from as *const u8, at as *mut u8, before.min(bytes)) };
        at as *mut u8
    }

    // -- those in between --

    unsafe fn take_middle(&mut self, l: Layout) -> *mut u8 {
        unsafe {
            let mut p = self.middle.allocate(l);
            if p.is_none() && self.part_for(l) {
                p = self.middle.allocate(l);
            }
            let Some(p) = p else { return ptr::null_mut() };
            self.taken += cost(l);
            p.as_ptr()
        }
    }

    /// Another part for `rlsf`, which has room for such a piece.
    unsafe fn part_for(&mut self, l: Layout) -> bool {
        // It looks for a piece in a list whose pieces are all long enough, which starts up to a 32nd later.
        let least = l.size().saturating_add(l.size() / 32).saturating_add(l.align()).saturating_add(6 * GRAIN);
        unsafe { self.part(least.max(PART)) || self.part(least) }
    }

    unsafe fn part(&mut self, bytes: usize) -> bool {
        let Some(p) = NonNull::new(self.take_large(bytes)) else { return false };
        // SAFETY: nobody else has these bytes.
        let took = unsafe { self.middle.insert_free_block_ptr(NonNull::slice_from_raw_parts(p, bytes)) };
        self.parts += took.map_or(0, |n| n.get());
        true
    }

    // -- small pieces --

    unsafe fn take_small(&mut self, class: usize) -> *mut u8 {
        unsafe {
            let mut page = self.pages[class];
            if page.is_null() {
                page = self.page(class);
                if page.is_null() {
                    return page.cast();
                }
            }
            let p = page.cast::<u8>();
            let place = if (*page).free > 0 {
                let place = (*page).free;
                (*page).free = p.add(place.into()).cast::<u16>().read();
                place
            } else {
                let place = (*page).fresh;
                (*page).fresh += ((class + 1) * STEP) as u16;
                place
            };
            (*page).used += 1;
            if is_full(page) {
                self.unlink(page);
            }
            p.add(place.into())
        }
    }

    unsafe fn give_small(&mut self, p: *mut u8) {
        unsafe {
            let page = page_of(p);
            let full = is_full(page);
            p.cast::<u16>().write((*page).free);
            (*page).free = (p as usize % PAGE) as u16;
            (*page).used -= 1;
            if full {
                self.link(page);
            }
            if (*page).used > 0 {
                return;
            }
            self.unlink(page);
            (*page).class = EMPTY;
            self.link(page);
            self.empty += 1;
            // What is empty at the border is for both again.
            while self.high < self.end && (*(self.high as *mut Page)).class == EMPTY {
                self.unlink(self.high as *mut Page);
                self.empty -= 1;
                self.high += PAGE;
            }
        }
    }

    /// The end of the last large piece.
    fn top(&self) -> usize {
        self.table[..self.count].last().map_or(self.begin, |t| t.0 + t.1)
    }

    /// Another page for pieces of a size.
    unsafe fn page(&mut self, class: usize) -> *mut Page {
        unsafe {
            let mut page = self.pages[CLASSES];
            if !page.is_null() {
                self.unlink(page);
                self.empty -= 1;
            } else if self.high - self.top() >= PAGE {
                self.high -= PAGE;
                page = self.high as *mut Page;
            } else {
                return page;
            }
            page.write(Page {
                next: ptr::null_mut(),
                former: ptr::null_mut(),
                free: 0,
                fresh: size_of::<Page>() as u16,
                used: 0,
                class: class as u16,
            });
            self.link(page);
            page
        }
    }

    unsafe fn link(&mut self, page: *mut Page) {
        unsafe {
            let first = &mut self.pages[usize::from((*page).class)];
            ((*page).former, (*page).next) = (ptr::null_mut(), *first);
            if !first.is_null() {
                (**first).former = page;
            }
            *first = page;
        }
    }

    unsafe fn unlink(&mut self, page: *mut Page) {
        unsafe {
            let Page { next, former, class, .. } = *page;
            if former.is_null() {
                self.pages[usize::from(class)] = next;
            } else {
                (*former).next = next;
            }
            if !next.is_null() {
                (*next).former = former;
            }
        }
    }
}

/// What `rlsf` takes for a piece, with the two words before it.
fn cost(l: Layout) -> usize {
    let aside = if l.align() > GRAIN { l.align() } else { 0 };
    (l.size() + aside + GRAIN / 2).next_multiple_of(GRAIN)
}

fn page_of(p: *mut u8) -> *mut Page {
    (p as usize / PAGE * PAGE) as *mut Page
}

unsafe fn is_full(page: *mut Page) -> bool {
    unsafe { (*page).free == 0 && usize::from((*page).fresh) + (usize::from((*page).class) + 1) * STEP > PAGE }
}
