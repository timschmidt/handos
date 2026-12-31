# Bluetooth keyboards

The usual firmware has no Bluetooth yet. This chapter is about one that was built with it, for a trial. It has been tried on the device with a computer that played a keyboard, but not yet with a real one.

## Which ones work

Keyboards with Bluetooth LE that pair in the safe way, called LE Secure Connections. That way came with Bluetooth 4.2.

- A keyboard with an older Bluetooth, the one before LE, never shows up in the list. The chip of this device does not hear it.
- One with LE that is older than 4.2, or was made without the safe way, shows up. When you pair it, HandOS says **Too old** and does not use it.
- Look at the box or the manual before you buy. "Bluetooth 3.0" does not work. "Bluetooth 5.0" alone does not promise it, as a maker may leave the safe way out.

No keyboard has been tried, so this guide cannot name one that works.

## Pairing

![Looking for keyboards](../../design/screens/10d-bluetooth-looking.png)

1. Open **Settings**, **Radios**, **Bluetooth**, and switch it on.
2. Put the keyboard into pairing mode. Its manual says how.
3. Choose **Look for keyboards**. It looks for one minute at most.
4. Tap your keyboard, or go to it and press `⏎`.
5. The screen shows six digits. Type them on the new keyboard, and then Enter there.

![The number](../../design/screens/10e-keyboard-passkey.png)

The number shows that you and the device mean the same keyboard, with nobody in between. Each try has a new one.

Some keyboards cannot take a number. HandOS then asks first, under **Not checked**, because nobody can tell if somebody stands in between and reads or types along. If you pair it all the same, the list says **Connected, not checked** for as long as you keep it.

Up to four keyboards can be paired, and one at a time is connected. A paired one comes back by itself when it is switched on. To remove one, go to it and press `sym` `T` for **Forget keyboard**.

## Typing

Its keys do what the built-in ones do, on every page. **Settings**, **Keys & touch**, **External keyboard** says what is printed on it: **US**, **UK** or **German**. The button at the lower right of the page **Bluetooth** does the same.

| Key | In the terminal | Elsewhere |
|---|---|---|
| Ctrl and a letter | Ctrl and that letter | The command with this letter in the menu, as `sym` and the letter |
| Ctrl, Shift and a letter | The command in the menu | The same as without Shift |
| Alt and a character | Escape, then the character | Nothing |
| Esc | Escape | Back |
| F1 to F12 | F1 to F12 | F10 opens the menu, the others do nothing |
| Tab | Tab | The next field; with Shift the one before |
| Windows or Command, alone | Home | Home |

It cannot lock the device, switch it off, or start a recording. Its keys for the volume and for music do nothing.

If the list says **Pair it again**, the keyboard has forgotten this device, for instance after a reset. Put it into pairing mode and tap it.

If the connection ends while a key is down, that key is let go.

## When the device is locked

A paired keyboard may wake the page for the PIN, and you can type the PIN on it. Wrong ones count as on the built-in keys. If that worries you, forget the keyboard or switch Bluetooth off: whoever has your keyboard can try PINs from some metres away.

After a restart no keyboard connects until you have unlocked the device once on its own keys. What pairing left behind is encrypted with your PIN, like the passwords of Wi-Fi networks. If the lock had to be made anew without the old PIN or the recovery code, pair the keyboards again.

## The battery, and what else stops it

- The device does not sleep while Bluetooth runs, so the battery lasts less long. How much less was not measured.
- On battery Bluetooth stops after five minutes without a key or a touch, and the page says **Stopped to save battery**. It goes on when you use the device. The keyboard cannot wake it then; press a key of the device.
- **Aeroplane mode** and the **Battery saver** switch it off.
- Bluetooth and an encrypted connection to the web may not fit into the memory together. Then the keyboard waits for as long as that takes, HandOS says so, and it comes back by itself.
- While it is off, or if no keyboard is paired and you are not on its page, nothing is sent and nothing listens.
