# buzz
The vibration motor.
Words: vibrate, haptic

## buzz::tick()
One short tick, as for a key.

```rune
buzz::tick();
```

## buzz::play(times: Vec)
A pattern in milliseconds: on, off, on, and so on. Two seconds at the most.

```rune
buzz::play([100, 50, 100]);
```
