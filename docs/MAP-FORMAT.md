# The `.hmap` file

One file holds one area. `crates/hand-map/src/format.rs` is the definition; this page explains it. Everything is little-endian. This is version 2; readers refuse version 1.

- **Header, 160 bytes:** `HMAP`, format version, bounding box in 1e-7 degrees, date of the data, up to six stored zooms, offsets of the sections, length of the largest tile, CRC-32. A checksum is no proof of good will: `Header::decode` also refuses zooms over 24 or out of order, empty rectangles and those that leave the world, and sections beyond 4 GB. Whoever opens a file also asks `Header::fits` whether every section lies in it.
- **Text:** title and attribution. A viewer must show the attribution.
- **Directories:** for each stored zoom, the tile rectangle row by row as `u32` offsets, with one more at the end. Two neighbouring values bound a tile, so finding one takes a single 8-byte read.
- **Name table:** `u32` file offsets sorted by search key, then the records: key, newline, name, newline, and 9 bytes with position and kind. Keys are lower case without accents. A name is stored once, and has one table entry for each of its words, which points at that word inside the key. A binary search needs at most about 60 short reads in a state-sized file.
- **Tiles:** Web Mercator tiles of 4096 × 4096 units. Features are sorted by kind, which is their drawing order: kind, name, points as zigzag varint steps. Areas are filled even-odd, so holes need no mark. Shapes reach 96 units beyond the tile, so wide roads meet at the edges.

Files are limited to 4 GB, the limit of a FAT32 card.

## Tile size

No tile is longer than `MAX_TILE`, 48 KiB. The tool ensures it and `Header::tile` refuses a longer one, so a reader needs one buffer of that size and never a second read for a tile. It was chosen for time: on the 40 MHz bus 48 KiB take at least 10 ms, with the overhead of the card perhaps 30 ms (not measured yet), which leaves most of the 150 ms for a tile to the drawing.

The tool stores zooms 6, 9, 11, 13 and 15. A zoom between them is drawn enlarged from the one below, so a stored tile serves two zooms (6: three, 15: five, up to 19). To thin a tile, `xtask/src/maps/thin.rs`

1. joins areas of one kind that touch, on a grid of half a pixel to two pixels, and drops specks;
2. joins streets that meet into long lines;
3. drops the stretches of a line that run so close to a more important one that no white would stay between them;
4. simplifies what is left to under a pixel at the deepest zoom the tile serves (a fifth of a zoom 15 pixel in the last level, which is enlarged up to 16 times);
5. if the tile is still too long, leaves out the pieces of least worth, a weight for the kind times the size. Only the densest centres get this far, and lose small buildings and driveways.

## Sea

OpenStreetMap has no sea, only coastlines with the land on their left. The tool chains them, closes gaps, leads loose ends (where the extract's ragged edge cut the coast) over empty ground out of the bounding box, and closes the rest along the box. The result is one set of rings, cut into tiles like a lake. Where the sea ends without a coast it gets no outline. The tool reports coast it could not use, and warns when towns lie in the sea.

## Names on the map

Settlements, lakes, parks, stations, summits and places are points. The second point of a settlement holds its population (in hundreds), for the order within the tile; that of a lake or park holds the width and height that its name may take.

`hand_map::label` chooses and places names and symbols. The result depends only on the tile and the zoom, and no label leaves its own 256 × 256 picture. So pictures can be made in any order, names never overlap across an edge, and nothing jumps while the map is dragged. The price is that a long name near an edge moves inwards, or is left out, and that a street on two pictures can carry its name on both.

## PMTiles

`cargo xtask maps build` also reads PMTiles version 3 with the vector tiles of the Protomaps basemap, from a file or an address with range requests (it runs `curl` for those). Their tiles have the same units, so no projection is needed; after that they go through the same thinning. If the file ends before zoom 15, its last zoom is enlarged. `hand_map::pmtiles` and `hand_map::mvt` are `no_std` and need no memory of their own, but directories and tiles are packed with gzip, which the caller must unpack.

`cargo xtask maps serve FOLDER` offers `.hmap` and `.pmtiles` files to the local network. `GET /` lists them as lines of `bytes sha256 name` (`-` instead of the checksum for `.pmtiles`); `GET /name` supports ranges, and `If-Range` with the `ETag` for resuming a download. It has no encryption and no password, and answers only private addresses. `cargo xtask maps list FOLDER` prints the same list, for a folder on any other web server.

`hand_net::maps` downloads files of such a list; `hand_net::pick` makes a map of a small area from a PMTiles file on a server, with `hand_map::make` in place of the thinning above: shapes are cut and simplified, but not joined. In such a file the names come after the tiles.

## Known gaps

- The sea next to an extract's ragged edge is partly a guess: a loose end of coast is led out in a straight line, and a piece of coast that fits nowhere is ignored (the tool names the place). Beyond a state's border the ground is blank, though roads and water continue there in reality.
- Areas whose outline leaves the extract keep only their closed rings; a lake on the border can be missing.
- Contour lines and hill shading are not in the format.
- A file cannot cross the 180th meridian.
