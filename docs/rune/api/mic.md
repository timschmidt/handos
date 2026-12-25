# mic
The microphone.
Words: record, audio, microphone

## async mic::record(seconds: i64) -> Result<String>
Records sound and gives the name of the new file in the app's folder.
Asks: mic

```rune
let name = mic::record(5).await?;
sound::play(name);
Ok(())
```
