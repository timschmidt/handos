# gps
Where the device is.
Words: position, place, location, satellite

A place is an object with `lat` and `lon`, in degrees. North and east are positive. Other keys in it are left alone, so you can add a `name`.

## async gps::here() -> Result<Place>
Finds the place now. It can take a minute under the open sky, and gives an `Err` when nothing is found.
Asks: gps

```rune
match gps::here().await {
    Ok(p) => println!(
        "{:.4}, {:.4}",
        p.lat,
        p.lon,
    ),
    Err(e) => println!("{e}"),
}
```

## gps::last() -> Option<Place>
The last known place, at once and without switching GPS on. `None` if there is none yet.
Asks: gps

```rune
if let Some(p) = gps::last() {
    println!(
        "{:.2}, {:.2}",
        p.lat,
        p.lon,
    );
}
```
