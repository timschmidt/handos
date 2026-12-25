//! The bodies of the fuzz targets and the driver they and the tests share:
//! a file through a decoder the way the player does it.
//!
//! Input: byte 0 chooses how the ring is refilled, bytes 1 and 2 a seek, the
//! rest is the file.

#![allow(clippy::missing_panics_doc, clippy::missing_errors_doc, dead_code)]

#[path = "drive.rs"]
pub mod drive;
#[path = "targets.rs"]
pub mod targets;
