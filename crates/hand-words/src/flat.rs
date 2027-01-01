//! A struct of texts as one list of them.
use core::mem::{MaybeUninit, offset_of};
use core::slice;

type Text = &'static str;

/// A type that is made of texts and nothing else.
///
/// # Safety
///
/// In memory it is the same as `[&'static str; N]`, for its own N, in the order
/// in which its texts are written in the source.
pub unsafe trait Words: Sized + 'static {}

// SAFETY: it is one.
unsafe impl Words for Text {}
// SAFETY: an array has no gaps.
unsafe impl<T: Words, const N: usize> Words for [T; N] {}
// SAFETY: no gaps and the right order, which a tuple does not promise: so the
// compiler looks.
unsafe impl Words for (Text, Text) {}
const _: () =
    assert!(offset_of!((Text, Text), 1) == size_of::<Text>() && size_of::<(Text, Text)>() == 2 * size_of::<Text>());

/// How many texts it has.
#[must_use]
pub const fn count<T: Words>() -> usize {
    size_of::<T>() / size_of::<Text>()
}

/// All its texts, in the order of the source.
#[must_use]
pub const fn texts<T: Words>(words: &T) -> &[Text] {
    // SAFETY: that is what `Words` promises.
    unsafe { slice::from_raw_parts((&raw const *words).cast(), count::<T>()) }
}

/// Takes the first part of `room` for a `T`, and returns it with the rest.
/// `None` if there is too little.
pub(crate) fn take<T: Words>(room: &'static mut [u8]) -> Option<(&'static mut [MaybeUninit<Text>], &'static mut [u8])> {
    let skip = room.as_ptr().align_offset(align_of::<Text>());
    let (own, rest) = room.get_mut(skip..)?.split_at_mut_checked(size_of::<T>())?;
    // SAFETY: aligned, as long as this, and lent for ever. Bytes may hold
    // anything, and so may these.
    Some((unsafe { slice::from_raw_parts_mut(own.as_mut_ptr().cast(), count::<T>()) }, rest))
}

/// What [`take`] gave, once each text is there.
pub(crate) fn filled<T: Words>(
    list: &'static mut [MaybeUninit<Text>],
    with: impl Fn(usize) -> Text,
) -> Option<&'static T> {
    for (i, t) in list.iter_mut().enumerate() {
        t.write(with(i));
    }
    if list.len() != count::<T>() {
        return None;
    }
    // SAFETY: all of it was just written, and `Words` promises the rest.
    Some(unsafe { &*list.as_ptr().cast() })
}

/// Does not compile for anything else.
#[doc(hidden)]
pub const fn made_of_words<T: Words>() {}

/// A struct of texts, which [`texts`] and [`load`](crate::load) can use. Its
/// fields are texts, arrays of them, pairs of two, and other such structs.
#[macro_export]
macro_rules! words {
    ($(#[$meta:meta])* pub struct $name:ident { $($(#[$of:meta])* pub $field:ident: $type:ty,)* }) => {
        $(#[$meta])*
        #[repr(C)]
        pub struct $name { $($(#[$of])* pub $field: $type,)* }

        // SAFETY: `repr(C)` keeps the order, and there is no gap between parts
        // that are all aligned and sized as texts are.
        unsafe impl $crate::Words for $name {}
        const _: () = { $($crate::made_of_words::<$type>();)* };
    };
}
