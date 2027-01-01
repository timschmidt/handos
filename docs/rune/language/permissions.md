# What an app may do
Words: permission, allow, security, private

You write no list of permissions. HandOS sees in the program which functions it uses, and asks the owner at the first use: "Let Places read your position?" The reference shows with each function what it asks for.

- Without a question: the app's own page, its own folder, time, sound, buzz, and opening Maps.
- With a question: calendar, contacts, tasks and notes (reading and changing are separate), position, microphone, the copied text, waking up later, and each web host. Also asking for [files](files) of the card and writing [messages](messages).

Some things the owner does again each time, on a page of HandOS's own: they choose the file, send the message, and see that the microphone is on. The app learns only what comes of it.

After a refusal the function gives `Err`, `None` or `false`, as if there were nothing. A good app goes on without it. With `?` the handler just ends.

```rune
pub async fn main() {
    match gps::here().await {
        Ok(place) => println!(
            "Here: {:.2}",
            place.lat,
        ),
        Err(why) => println!(
            "No place: {why}",
        ),
    }
}
```

An app cannot get out of its folder, read passwords, send messages by itself, or stop the device: a handler that runs too long, or takes too much memory, is ended with a message.
See: errors, app
