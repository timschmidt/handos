# VPN

A VPN leads everything that HandOS does on the network through a tunnel to a computer that you trust: the terminal, maps, the clock, Reticulum, and your own apps. Two things come of it. You reach computers at home that nothing else leads to. And whoever runs the Wi-Fi where you are sees only that there is a tunnel, and where it goes.

HandOS knows one kind, WireGuard, and one tunnel at a time. It goes over Wi-Fi. It was tried on the device with the WireGuard of Linux on a computer in the same Wi-Fi, not yet with a server on the Internet.

Everything is done in **Settings**, **VPN**. There are two ways: with a file, or by hand.

The pages use the words of OpenWrt, the system of many routers that can be the server. **Interface** is this side, **Peer** the other. With another server the words are the same or nearly so.

## With a file

Whoever runs the server, you or a company, gives you a file whose name ends in `.conf`. Each device needs a file of its own: two devices with the same one push each other out.

1. Copy it to the card: into no folder, or into one that lies in none.
2. **Settings**, **VPN**, **From card…**, and choose it. The page **New VPN** shows where it leads.
3. **Use it**. It is stored on the device and switched on.
4. **Delete file**. The file still has the keys, and whoever takes the card could read them. HandOS writes over it before it deletes it. A card may keep an old copy inside all the same, where only a laboratory finds it. If that matters to you, enter the VPN by hand.

![New VPN](../../design/screens/17i-vpn-file.png)

A file that lies deeper can be opened in **Files**. Only IPv4 works. Addresses with colons are left out, and a server that has only such a one is refused. Lines with commands for a computer, such as `PostUp`, do nothing here.

## By hand

**Settings**, **VPN**, **By hand…**. What is grey in an empty field is what it is taken for. Every key ends with `=`, which may be left out.

![Interface](../../design/screens/17m-vpn-new.png) ![Peer](../../design/screens/17l-vpn-peer.png)

| Interface | | In a file |
|---|---|---|
| Private key | leave it empty and the device makes its own, which never leaves it. Or the one that the server's owner has made for you | `PrivateKey` |
| IP addresses | of this device in the tunnel, as `10.0.0.2/32` | `Address` |
| DNS servers | one or two, asked through the tunnel | `DNS` |
| MTU | leave it empty, unless you were told a number | `MTU` |

| Peer | | In a file |
|---|---|---|
| Public key | that of the server | `PublicKey` |
| Preshared key | if the server has one for you, see [below](#the-preshared-key-and-quantum-computers) | `PresharedKey` |
| Allowed IPs | what the tunnel leads to, as `192.168.1.0/24`. Empty: everything | `AllowedIPs` |
| Endpoint host, Endpoint port | where the server is on the Internet | `Endpoint` |
| Persistent keep alive | in seconds. 25 if something must be able to reach this device at any time, otherwise leave it empty: it costs battery | `PersistentKeepalive` |

If the device has made its key, the page then shows **Public key of this device**. The server has to know it. Enter it there, and then switch the VPN on.

## With a router that runs OpenWrt

The router needs the package `luci-proto-wireguard`. These steps follow its pages as they are in the source of LuCI at the end of 2026; they were not tried with a router.

Once, on the router: “Network”, “Interfaces”, “Add new interface”, with the protocol “WireGuard VPN”. “Generate new key pair”; “Listen Port” 51820; “IP Addresses” `10.0.0.1/24`, or another network that is used nowhere else. In the firewall, put the interface into a zone that may reach what you want to reach, and let UDP to port 51820 in from the Internet.

For this device, in the tab “Peers”, “Add peer”. Then one of two ways.

The router makes the keys, and you carry a file:

1. Under the peer, “Generate new key pair”, and “Generate preshared key”. **Allowed IPs** is the address of this device in the tunnel, `10.0.0.2/32`.
2. Save and apply. In the same peer “Generate configuration…”, then “Download peer configuration file”. Look at “Connection endpoint” first: it must be a name or address at which the router is found from the Internet.
3. Go on as [with a file](#with-a-file).

Or this device makes its key, which then never leaves it:

1. Here: **By hand…**. **IP addresses** `10.0.0.2/32`. Under **Peer** the “Public Key” of the router's interface as **Public key**, and the router as **Endpoint host**. **Save**.
2. On the router: “Public Key” of the peer is the **Public key of this device** that the page shows now. **Allowed IPs** is `10.0.0.2/32`. Save and apply.
3. Here: switch **VPN** on.

**Allowed IPs** is on both sides, and means something else on each: on the router the address of this device, here what the router leads to.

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

## The preshared key, and quantum computers

What you send today could be recorded, and read in many years with a quantum computer. The usual keys of WireGuard do not prevent that. One thing does: a **Preshared key**, a secret that both sides know from the start. In the file it is the line `PresharedKey`. The page says **yes, quantum-safe** or **none, not quantum-safe**.

If you run the server, make one with `wg genpsk`, or in OpenWrt with “Generate preshared key”, and enter it on both sides. It helps only if it came to you by a way that nobody has recorded: on the card, not by mail.

What is encrypted already stays so within the tunnel, such as the terminal. See [Recorded today, read in twenty years](lock.md#recorded-today-read-in-twenty-years).

## If it does not connect

- **Server’s name not found**: the Wi-Fi leads nowhere, or wants a login first.
- **The server does not answer**: WireGuard does not say why. Does the server know this device's public key? Is the preshared key the same on both sides? Some networks let no VPN through.
- The clock may be the reason too. A server takes no greeting that is older than the last one. HandOS writes down how far it has come, so an empty battery does no harm. But if the same keys were used before on another device, or before this one was erased, set the clock right: **Settings**, **Date & time**. Then it connects by itself.
- It is connected, but no name is found: the VPN names none under **DNS servers**, or one it does not lead to. If nothing may go beside it, HandOS then asks nobody, and only addresses in numbers work.
- **Its keys are lost**: the lock was made anew. Open the file again, or forget the VPN.

## Forgetting it

On its page press `sym` `T` for **Forget VPN**. From then on everything goes by the Wi-Fi alone.
