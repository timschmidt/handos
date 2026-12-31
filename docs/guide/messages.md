# Messages and phone

Messages go over Wi-Fi today, by Reticulum. The LoRa radio only listens: what the mesh says appears here too, and nothing can be sent to it. Nothing speaks to a modem yet.

## Messages

One inbox for every network.

![A conversation](../../design/screens/31-conversation.png)

- Sent is not read. The words under a message say how far it is known to have come: **Waiting**, **Sent**, **Passed on**, **Delivered**, or **Not delivered**.
- A name is only what somebody says of themselves. The words **only heard** mark whoever you have never written to or kept. If two have the same name, the end of the key stands behind each: compare it when you meet.

![Somebody who took a friend's name](../../design/screens/30b-only-heard.png)

| Keys | What they do |
|---|---|
| `shift` `⏎` | Sends, as the arrow beside the text does. `⏎` alone makes a new line. **Enter sends** in **Settings**, **Keys & touch** turns that round |
| `sym` `R` | **Reticulum**, in the list |
| `sym` `D` | **Channel details**: who can read it |
| `sym` `N` | **Mesh nodes**: who was heard |
| `sym` `T` | **Delete conversation**, in the list |

## Reticulum, over Wi-Fi

Reticulum is a network of its own on top of others. HandOS speaks its message format, LXMF, with an implementation of its own.

![Reticulum](../../design/screens/36-reticulum.png)

1. Join a Wi-Fi network, and see that the clock is right: each message carries the time.
2. In **Messages**, `sym` `R` for **Reticulum**, or in **Settings**, **Radios**, **Reticulum**: enter a server. HandOS brings none; ask the people you want to write with which one they use. It must take connections by TCP. The usual port is 4242.
3. **Make one** makes your address. Its key stays on this device and is sealed like your messages.
4. Switch on **Connect over Wi-Fi**.
5. **Announce** tells everybody on the network your address, your name and your key. The first time it needs some minutes of reckoning in the background. Without it, only who has your address can write to you.

**Write to…** begins a conversation with an address that you were given: 32 digits. Compare them, not the name. The answer to your first message shows that it is the right one.

- **Waiting**: not sent yet, for want of a network, or because nobody has told the way to the other side yet. **Sent**: it has left the device. **Delivered**: the other device has confirmed it. **Not delivered**: a day has passed, and it is not tried again.
- A message without a confirmation is sent again after 30 seconds, 2 minutes, 10 minutes, an hour and then every 3 hours. The other side sees it once.
- One message holds 240 bytes. An "é" counts two, most symbols three or four. The number at the lower right says how many are left; a longer text is not sent and not cut.
- **sender not checked** stands with a message when the sender's key is not known yet: anybody could have written it.
- **Messages of strangers** can be switched off. Then nothing of people you never wrote to is taken, and they are not told that it came.

What others learn: the server sees the address of your network, when you are connected, and the addresses, times and sizes of your messages, but not what is in them. Whoever watches your Wi-Fi or the line sees the same, for the connection to the server itself is not encrypted. Somebody who gets hold of your key later can read what they recorded before.

## The mesh

Short messages from device to device by LoRa radio, without a phone network. Other devices pass them on. HandOS only listens: a conversation of the mesh says so where you would write, and whoever writes to you gets no answer. To see who is near, switch on **LoRa mesh** in **Settings**, **Radios** and open its row.

![Who was heard](../../design/screens/32-nodes.png)

Two things are worth knowing about a mesh:

- A public channel is public. Everybody near the mesh can read it.
- A private channel can be read by whoever has its key. A person who leaves still has it, so make a new one then.

## Phone

Calls and text messages with a SIM card, on the 4G model only.

![The phone](../../design/screens/33-phone.png)

Do not count on this device for an emergency call.
