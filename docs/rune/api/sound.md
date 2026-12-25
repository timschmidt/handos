# sound
Tones and recordings. Nothing happens on a model without sound.
Words: audio, music, tone

## sound::beep(hertz: i64, ms: i64)
A tone of a height in hertz and a length in milliseconds. 440 is the tone A.

```rune
sound::beep(440, 200);
```

## sound::play(name: String)
Plays a sound file from the app's folder, for example a recording made with [mic::record](mic::record).

```rune
sound::play("bell.wav");
```
