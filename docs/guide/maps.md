# Maps

Maps of whole regions, on the card, without a network. Roads, paths, water, woods, peaks, and the names of all of them.

![A map](../../design/screens/40-map.png)

## Getting a map

HandOS has no maps of its own and no server that offers them. You make a map file on a computer, from the free data of OpenStreetMap, and copy it to the folder `Maps` of the card. Today that needs the source of HandOS and a command line:

```sh
cargo xtask maps build district-of-columbia-latest.osm.pbf dc.hmap
```

The extracts are offered by [Geofabrik](https://download.geofabrik.de), by country and region. Take a small region first.

If there is no card, or no map on it, Maps says so and still shows your position in numbers.

## Maps

Drag to move the map. It stops a little beyond the edge of the maps on the card. The buttons at the upper right come closer and go further away, and so do the keys `O` and `I`. The magnifier finds a place by its name; the name itself comes first, then longer ones that begin like it.

| Keys | What they do |
|---|---|
| arrows | Move the map |
| `O` and `I` | Closer, further away |
| `sym` `P` | **Position**: goes to where you are |
| `sym` `T` | **Track** |
| `sym` `N` | **Save place…** |
| `sym` `L` | **Places** |
| `sym` `G` | **GPS** |
| `sym` `A` | **Saved areas** |
| `sym` `S` | **Save area** |

## Where you are

GPS needs a view of the sky. After a long time without use it may take some minutes; **GPS** shows the satellites as they come in. If it is off, that page has **Switch on**.

![GPS](../../design/screens/42-gps.png)

## Recording a way

**Track** draws the way behind you and counts distance, time and climb. **Mark** marks a place on it. **Finish** ends it. The track lies on the card in the folder `Tracks`, and is written there every ten seconds, so an empty battery does not take it away. Without a card it waits for one, but only until the device restarts.

![A track](../../design/screens/43-track.png)

GPS uses a good part of the battery while a track runs.

## Places and tracks

To keep a place, hold a finger on it in the map, or press `sym` `N` for **Save place…** and give it a name. There is room for 100.

![Places](../../design/screens/44b-map-places.png)

The page **Places** shows how far away each is and in which direction. `⏎` shows it on the map. The second page there, **Tracks**, has the finished tracks with their numbers.

| Keys | What they do |
|---|---|
| `sym` `N` | **Save place…** |
| `sym` `E` | **Rename…** |
| `sym` `T` | **Delete** |

Both are GPX files on the card, which other programs can read as well.

## Loading a map by Wi-Fi

**Save area** can fetch a part of a map from a server of your own: on a computer in the same network, `cargo xtask maps serve` offers a folder. Its address goes into the page **Map server**. This has run in the simulator, and not on the device yet. Copying the file to the card is the sure way.

## Do not rely on it alone

A map can be old or wrong, and a battery can be empty. For a walk where that would matter, take a paper map as well.

The map data is © OpenStreetMap contributors, under the Open Database Licence.
