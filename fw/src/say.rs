//! Everything that this firmware prints goes to the USB port, for the bench,
//! except while a computer syncs there: see [`crate::port`].
//!
//! A release prints nothing: whoever holds the device could read along. The
//! arguments are still worked out, because some of them do something.

#[cfg(not(feature = "release"))]
macro_rules! println {
    ($($all:tt)*) => { crate::port::print(::core::format_args!($($all)*)) };
}

#[cfg(feature = "release")]
use esp_println as _;

#[cfg(feature = "release")]
macro_rules! println {
    ($($all:tt)*) => {{ _ = ::core::format_args!($($all)*); }};
}

/// A text that the installers look for in an image, before they let it onto a device: tools/install.py and
/// crates/hand-install. It stands in a release too, which prints nothing, and only if the code around it is there.
#[inline(always)]
pub fn mark(text: &'static str) {
    core::hint::black_box(text);
}
