# The `.hmap` file

One file holds one area. `crates/hand-map/src/format.rs` is the definition; this page explains it. Everything is little-endian.

- **Header, 128 bytes:** `HMAP`, format version, bounding box in 1e-7 degrees, date of the data, up to four stored zooms, offsets of the sections, CRC-32.
- **Text:** title and attribution. A viewer must show the attribution.
- **Directories:** for each stored zoom, the tile rectangle row by row as `u32` offsets, with one more at the end. Two neighbouring values bound a tile, so finding one takes a single 8-byte read.
- **Name table:** `u32` file offsets sorted by search key, then the records: position, kind, key, name. A name has one record for each of its words. Keys are lower case without accents. A binary search needs at most about 40 short reads in a country-sized file.
- **Tiles:** Web Mercator tiles of 4096 × 4096 units. Features are in drawing order: kind, name, points as zigzag varint steps. Areas are filled even-odd, so holes need no mark. Shapes reach 96 units beyond the tile, so wide roads meet at the edges.

The tool stores zooms 6, 9, 12 and 14. Zooms between and beyond (to 19) are drawn enlarged from the one below. Files are limited to 4 GB, the limit of a FAT32 card.

## Known gaps

- Sea is not filled: coastlines are drawn as lines only.
- Zoom 12 tiles in dense cities are large (262 KB in central Washington). They need thinning before the device reads them.
- The tool keeps the whole extract's shapes in memory. It has been run on extracts up to 21 MB.
- PMTiles input is not written yet.
