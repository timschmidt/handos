//! In place of `bluetooth`, without that feature: nobody has to make room, and
//! no keyboard types.
use crate::system::System;
use hand_apps::Shell;

#[cfg(feature = "doze")]
pub const fn is_running() -> bool {
    false
}

pub struct Resting;

impl Drop for Resting {
    fn drop(&mut self) {}
}

pub async fn make_room(_: usize) -> Option<Resting> {
    None
}

pub async fn with_room<T>(mut take: impl FnMut() -> Option<T>) -> Option<(T, Option<Resting>)> {
    take().map(|t| (t, None))
}

pub async fn news() {
    core::future::pending().await
}

pub const fn type_in(_: &mut Shell, _: &mut System, _: u64) -> bool {
    false
}

pub const fn trade(_: &mut Shell, _: &mut System, _: u64) -> Option<u64> {
    None
}
