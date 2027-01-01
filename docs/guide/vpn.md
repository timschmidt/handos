# VPN

A VPN leads everything that HandOS does on the network through a tunnel to a computer that you trust: the terminal, maps, the clock, Reticulum, and your own apps. Two things come of it. You reach computers at home that nothing else leads to. And whoever runs the Wi-Fi where you are sees only that there is a tunnel, and where it goes.

HandOS knows one kind, WireGuard, and one tunnel at a time. It goes over Wi-Fi. It was tried on the device with the WireGuard of Linux on a computer in the same Wi-Fi, not yet with a server on the Internet.

## With a file

Whoever runs the server, you or a company, gives you a file whose name ends in `.conf`. Each device needs a file of its own: two devices with the same one push each other out.

1. Copy it to the card.
2. Open it in **Files**. The page **New VPN** shows where it leads.
3. **Use it**. It is stored on the device and switched on.
4. **Delete file**. The file still has the keys, and whoever takes the card could read them. HandOS writes over it before it deletes it. A card may keep an old copy inside all the same, where only a laboratory finds it. If that matters to you, enter the VPN by hand.

![New VPN](../../design/screens/17i-vpn-file.png)

Only IPv4 works. Addresses with colons in the file are left out, and a server that has only such a one is refused. Lines with commands for a computer, such as `PostUp`, do nothing here.

## By hand

**Settings**, **Radios**, **Wi-Fi**, **VPN**, **By hand…**. The names in grey are those of a `.conf` file. The device makes its own key, which never leaves it. When you have saved, the page shows **This device’s key, for the server**: enter it there, and then switch the VPN on.

![By hand](../../design/screens/17h-vpn-form.png)

## The page

![VPN](../../design/screens/17e-vpn.png)

The line below **VPN** says how it is. **Connected** means that the server has answered. It is tried again by itself, also in another network and after a restart. A terminal that is open goes on when you change from one Wi-Fi to another.

**Nothing beside it** is the switch that matters if you use the VPN to hide something:

- On: while the tunnel is down, HandOS sends nothing else over the Wi-Fi, not even the question for a name or for the time. Apps then say that the VPN is down. What still goes out is what the tunnel itself needs: the device asks the Wi-Fi for an address, asks for the name of your server, and calls that server.
- Off: what the VPN leads to goes through it, and never beside it. Everything else goes by the Wi-Fi as before.

If the VPN leads to every address, the switch is on and stays on.

In **Radios** the line of the Wi-Fi ends with **no VPN** while the tunnel is wanted and down. There is no sign for it at the top of the screen.

## After a restart

The keys are encrypted with your PIN, as the passwords of Wi-Fi are. So after a restart there is no VPN until you have unlocked the device once. If it is on, nothing goes beside it until then. Without a PIN the keys are not protected from somebody who copies the memory of the device.

## The shared key, and quantum computers

What you send today could be recorded, and read in many years with a quantum computer. The usual keys of WireGuard do not prevent that. One thing does: a **Shared key**, a secret that both sides know from the start. In the file it is the line `PresharedKey`. The page says **yes, quantum-safe** or **none, not quantum-safe**.

If you run the server, make one with `wg genpsk` and enter it on both sides. It helps only if it came to you by a way that nobody has recorded: on the card, not by mail.

What is encrypted already stays so within the tunnel, such as the terminal. See [Recorded today, read in twenty years](lock.md#recorded-today-read-in-twenty-years).

## If it does not connect

- **Server’s name not found**: the Wi-Fi leads nowhere, or wants a login first.
- **The server does not answer**: WireGuard does not say why. Does the server know this device's key? Is the shared key the same on both sides? Some networks let no VPN through.
- The clock may be the reason too. A server takes no greeting that is older than the last one. HandOS writes down how far it has come, so an empty battery does no harm. But if the same keys were used before on another device, or before this one was erased, set the clock right: **Settings**, **Date & time**. Then it connects by itself.
- It is connected, but no name is found: the VPN names no server for names under **DNS**, or one it does not lead to. If nothing may go beside it, HandOS then asks nobody, and only addresses in numbers work.
- **Its keys are lost**: the lock was made anew. Open the file again, or forget the VPN.

## Forgetting it

On its page press `sym` `T` for **Forget VPN**. From then on everything goes by the Wi-Fi alone.
