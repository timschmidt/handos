# Maps on this computer

Map data that you download or build lies here. Git ignores everything in this folder except this text and `.gitignore`.

```sh
cargo xtask maps get michigan                  # download it, and build maps/michigan.hmap
cargo xtask maps send michigan --card FOLDER   # onto a card in this computer's reader
cargo xtask maps send michigan                 # onto the card in the device, by USB
```

`get` takes the regions of [Geofabrik](https://download.geofabrik.de). `cargo xtask maps regions mich` looks for their names. A download that broke off goes on where it was. What is here already is not fetched again, unless you say `--new`.

`send --card` needs the folder where the card is mounted, such as `/run/media/you/CARD`. It reads the copy again and compares it.

`send` without it uses [`handsync`](../docs/guide/backup.md): pair this computer once with `cargo run --release -p handsync -- pair FOLDER`. The device then asks you before it takes the file. A card reader is much faster, which matters for a file of hundreds of megabytes.

| File | What it is |
| --- | --- |
| `michigan.osm.pbf` | the download, only needed to build the map again |
| `michigan.hmap` | the map for HandOS, which belongs into the folder `Maps` of the card |
| `*.part` | something unfinished |

The data is © OpenStreetMap contributors, under the [Open Database Licence](https://www.openstreetmap.org/copyright). So are the files that are made from it.
