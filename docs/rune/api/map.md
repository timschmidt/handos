# map
Distances, directions, and the Maps app.
Words: distance, place, route

A map inside your own page is [ui::map](ui::map).

## map::show(place: Place, text: String)
Opens Maps with a pin at the place.

```rune
map::show(
    #{ lat: 38.89, lon: -77.03 },
    "Home",
);
```

## map::far(a: Place, b: Place) -> f64
The distance between two places in metres, in a straight line.

```rune
let a = #{
    lat: 38.89, lon: -77.03,
};
let b = #{
    lat: 38.90, lon: -77.04,
};
println!(
    "{:.1} km",
    map::far(a, b) / 1000.0,
);
```

## map::bearing(a: Place, b: Place) -> f64
The direction from `a` to `b` in degrees: 0 is north, 90 is east.

```rune
let a = #{
    lat: 38.89, lon: -77.03,
};
let b = #{
    lat: 38.90, lon: -77.04,
};
println!(
    "{:.0} degrees",
    map::bearing(a, b),
);
```
