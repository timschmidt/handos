# messages
Prepare a message. The owner sends it.
Words: message, mesh, send, chat

## async messages::write(to: String, text: String) -> bool
Opens a message ready to send, to a contact or a channel. Only the owner can press Send. True if it was sent.

```rune
let text = "I am at the station.";
let sent = messages::write(
    "Ada", text,
).await;
if sent {
    ui::toast("Sent");
}
```
