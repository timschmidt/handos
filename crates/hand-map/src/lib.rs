//! HandOS offline maps.
//!
//! One `.hmap` file holds an area: vector tiles at a few zoom levels, a name
//! index and the source's attribution. `cargo xtask maps build` makes it on a
//! PC; the device reads it from the card. The format is described in
//! `docs/MAP-FORMAT.md` and defined by [`format`].
//!
//! - [`format`]: header, tile addressing, feature encoding.
//! - [`draw`]: a tile to a 256 × 256 one-bit picture, with an 8 KiB scratch.
//! - [`label`]: which names and symbols go on a picture, and where.
//! - [`names`]: search keys and the binary search over the name index.
//! - [`raster`]: a coloured picture of a map in black and white.
//! - [`geo`]: pixels, distance, bearing, scale, UTM and MGRS, in the whole
//!   numbers of [`fixed`].
//! - [`track`] and [`gpx`]: thinning a track, and GPX files as streams.
//! - [`pmtiles`] and [`mvt`]: the other map source, PMTiles files with vector
//!   tiles of the Protomaps basemap. [`make`] turns them into tiles of our own.
//!
//! The crate allocates nothing and does no I/O. Callers read byte ranges and
//! pass them in, so the same code runs on the device and on a PC.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod draw;
pub mod fixed;
pub mod format;
pub mod geo;
pub mod gpx;
pub mod label;
pub mod make;
pub mod mvt;
pub mod names;
pub mod pmtiles;
pub mod raster;
pub mod track;
