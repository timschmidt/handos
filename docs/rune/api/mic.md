# mic
The microphone.
Words: record, audio, microphone, memo, voice

## async mic::record(seconds: i64) -> Result<String>
Records sound, for 10 minutes at most, and gives its name for [sound::play](sound::play). HandOS shows a page with the level meanwhile, and Stop. The recording also ends when the app is left or the device locks; what was recorded until then is kept. It is on the card, in the app Recorder, where only the owner can delete it. [store::names](store::names) lists it and [store::remove](store::remove) makes the app forget it.
Asks: mic

```rune
let name = mic::record(5).await?;
sound::play(name);
Ok(())
```
