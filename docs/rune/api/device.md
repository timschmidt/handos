# device
The device itself.
Words: battery, hardware, random

## device::battery() -> i64
How full the battery is, in per cent.

```rune
println!(
    "{} %", device::battery(),
);
```

## device::random(from: i64, to: i64) -> i64
A whole number by chance, from `from` to `to`, both included.
Words: dice, chance

```rune
println!(
    "You threw {}",
    device::random(1, 6),
);
```

## device::has(part: String) -> bool
Whether a part is built in: `"gps"`, `"sound"`, `"motion"`, `"modem"`, `"lora"`.

```rune
if device::has("sound") {
    sound::beep(440, 200);
}
```
