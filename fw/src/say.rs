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
