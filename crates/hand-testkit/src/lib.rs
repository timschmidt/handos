//! Helpers for the tests of crates that read data from outside. Runs on the PC only, so it uses `std`.
//!
//! * [`adversarial`]: inputs cut or damaged at every byte, length fields at their edges, hostile names,
//!   and a `proptest` configuration that gives the same run every time.
//! * [`replay`]: runs the stored fuzz inputs of the crate under test: `tests/corpus/<target>/` and
//!   `tests/regress/<target>/`.
//! * [`scratch`]: a folder for test files that is gone when the test ends.
//! * [`tools`]: programs of the PC to compare with, and what happens when they are missing.
//! * [`netns`]: a network for one test, and the kernel's own WireGuard in it.
//! * [`updates`]: somebody who signs updates.
pub mod adversarial;
pub mod netns;
pub mod replay;
pub mod scratch;
pub mod tools;
pub mod updates;

pub use scratch::Scratch;
pub use tools::tool;

/// The folder of the crate whose tests are running; Cargo sets the variable for every test.
fn crate_dir() -> std::path::PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR").expect("run by cargo").into()
}
