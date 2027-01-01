# messages
Prepare a message. The owner sends it.
Words: message, mesh, send, chat

## async messages::write(to: String, text: String) -> bool
Shows a message, ready to send, to a person or a channel. The owner can change both, and only they can send it. If nobody has the name `to`, they choose somebody. True if it was sent.
Asks: messages

```rune
let text = "I am at the station.";
let sent = messages::write(
    "Ada", text,
).await;
if sent {
    ui::toast("Sent");
}
```
