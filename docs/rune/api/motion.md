# motion
How the device is held and moved.
Words: sensor, tilt, steps, shake

## motion::now() -> Object
The pull on the device in g, as `x`, `y` and `z`. Flat on a table, `z` is about 1.
Gives: #{ x: 0.0, y: 0.0, z: 1.0 }

```rune
let m = motion::now();
if m.z < -0.8 {
    println!("Face down");
}
```

## motion::steps() -> i64
Steps counted today.

```rune
println!(
    "{} steps", motion::steps(),
);
```
