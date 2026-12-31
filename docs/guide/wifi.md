# Wi-Fi

Wi-Fi sets the clock, and lets your own apps fetch something from the web if you allow it. Nothing else in HandOS needs it.

## Joining a network

1. Open **Settings**, **Radios**, **Wi-Fi**. If the switch at the top is off, switch it on.
2. Wait for the list. The device finds networks by listening only.
3. Tap your network, or go to it and press `⏎`.
4. Type the password. It has 8 characters or more.

![Wi-Fi](../../design/screens/17-wifi.png)

The line of the network says how it went: **Connected**, **Wrong password**, **No address** and so on. Next time it joins by itself.

Finding networks, joining one with WPA2 and joining it again by itself were seen on the device, with one router.

## What does not work

- A network that offers WPA3 only. It shows **Needs WPA3**. Many routers can offer WPA2 beside it.
- A network with the old WEP lock. It shows **Not safe: old**.
- A network that wants a login on a web page, as in hotels: **Needs a login**. HandOS has no browser.

## Forgetting a network

Go to it and press `sym` `T` for **Forget network**. Its password is deleted here.

## After a restart

Passwords of networks are encrypted with your PIN. So after a restart the device joins no network until you have unlocked it once.

## Aeroplane mode

**Radios** has **Aeroplane mode** at the top. It switches Wi-Fi and LoRa off at once, and later brings back what was on. Until then their switches stay off and say why. GPS only listens and may stay on.

![Radios](../../design/screens/10-radios.png)
