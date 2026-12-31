# Messages and phone

The device shows neither of them today: the radio only listens, and nothing speaks to a modem. What you can see is who is near: in **Settings**, **Radios**, switch on **LoRa mesh** and open its row. This chapter says what the rest will be for. You can try the screens in the simulator.

## Messages

Short messages from device to device by LoRa radio, without a phone network. Other devices pass them on. This is the mesh.

![A conversation](../../design/screens/31-conversation.png)

Four things are worth knowing before you use a mesh:

- A public channel is public. Everybody near the mesh can read it.
- A private channel can be read by whoever has its key. A person who leaves still has it, so make a new one then.
- Sent is not read. The mark beside a message says how far it is known to have come: **Sent**, **Passed on**, **Delivered**, or **Not delivered**.
- A name is only what somebody says of themselves. The words **only heard** mark whoever you have never written to or kept. If two have the same name, the end of the key stands behind each: compare it when you meet.

![Somebody who took a friend's name](../../design/screens/30b-only-heard.png)

| Keys | What they do |
|---|---|
| `⏎` | Sends |
| `sym` `D` | **Channel details**: who can read it |
| `sym` `N` | **Mesh nodes**: who was heard |
| `sym` `T` | **Delete conversation**, in the list |

![Who was heard](../../design/screens/32-nodes.png)

## Phone

Calls and text messages with a SIM card, on the 4G model only.

![The phone](../../design/screens/33-phone.png)

Do not count on this device for an emergency call.
