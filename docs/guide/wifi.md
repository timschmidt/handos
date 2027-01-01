# Wi-Fi

Wi-Fi sets the clock, and lets your own apps fetch something from the web if you allow it. Nothing else in HandOS needs it.

## Joining a network

1. Open **Settings**, **Radios**, **Wi-Fi**. If the switch at the top is off, switch it on.
2. Wait for the list. The device finds networks by listening only.
3. Tap your network, or go to it and press `⏎`.
4. Type the password. It has 8 characters or more.

![Wi-Fi](../../design/screens/17-wifi.png)

The line of the network says how it went: **Connected, WPA2**, **Wrong password**, **No address** and so on. Next time it joins by itself.

Finding networks, joining one with WPA2 and joining it again by itself were seen on the device, with one router.

## What does not work

- A network that offers WPA3 only. It shows **Needs WPA3**. Many routers can offer WPA2 beside it.
- A network with the old WEP lock. It shows **Not safe: old**.
- A network of a company or school that wants a name and a password: **Needs a login**.
- A network that leads to a web page first, as in hotels. See below.

## A network that leads to a web page

In hotels, trains and cafés a network often lets nobody through before they have signed in on a web page. HandOS has no browser for that. To find out, tap the network that you have joined, or press `sym` `N` for **Test network**. Its line then says one of these:

- **Internet works**.
- **Wants a sign-in**. Use the hotspot of your phone instead. Or ask whoever runs the network to let the device in: HandOS shows the address that they need for it. Then press **Test again**.
- **No Internet**. Nobody answers at all.

The test asks for a page of this project on github.io, without encryption. So that server sees your internet address. HandOS makes this test only when you ask for it. If you use a [VPN](vpn.md), switch it off for the test: nothing goes past it, so the answer would be **No Internet**. All this was tried in the simulator, not yet in a hotel.

## Who can read along

What comes over https is encrypted: that is what your own apps use, and a map server whose address begins with `https://`. The device checks that it speaks with the right server, and otherwise fetches nothing.

Somebody could record this today and read it in many years, with a quantum computer. HandOS prevents that where the server can do its part, which many can by now. For your map server the page **Map server** says which it is, once the server has answered:

- **Encrypted, also against quantum computers**
- **Encrypted, not against quantum computers**: the server is too old for it. Today nobody can read along here either.

If a server only ever shows **No answer** but works on a computer, it may be one of the few old ones that break off at the longer greeting which this needs. The device does not try again with less, as somebody on the way could bring that about on purpose.

Not protected in this way: the Wi-Fi itself, so also what goes to a map server at an address with `http://`, which is allowed at home only. That somebody visits a server, and which one, can always be seen. A [VPN](vpn.md) hides both from the network that you are in.

## Forgetting a network

Go to it and press `sym` `T` for **Forget network**. Its password is deleted here.

## After a restart

Passwords of networks are encrypted with your PIN. So after a restart the device joins no network until you have unlocked it once.

## Aeroplane mode

**Radios** has **Aeroplane mode** at the top. It switches every radio that sends off at once: Wi-Fi, LoRa, Bluetooth and the mobile network. Later it brings back what was on. Until then their switches stay off, and their lines say **Off in aeroplane mode**. GPS only listens and may stay on.

![Radios](../../design/screens/10-radios.png)
