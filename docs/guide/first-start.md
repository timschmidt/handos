# The first start

HandOS asks six things. Each can be skipped with **Skip** and changed later in **Settings**. **Back** goes one step back.

| Step | What it decides |
|---|---|
| **Clock and units** | 12 or 24 hours, km or miles, °C or °F, and the first day of the week. |
| **Time zone** | Type a city or a country. Summer time then comes by itself. |
| **Radio region** | The rules for the LoRa radio differ by country. HandOS does not transmit until you choose, and in this version not even then. |
| **Name on the mesh** | The name that others will see beside your messages, once there are messages. It is sent in the open, so take a nickname. |
| **Model** | **Audio** or **4G**. They look alike to HandOS. Look at the device: the first has a socket for headphones, the second a place for a SIM card. |
| **PIN** | Four to eight digits. More about it below. |

![A step of the first start](../../design/screens/11-setup.png)

## Choosing a line

Tap it, or go up and down with the arrows and press `⏎`. This keyboard has no arrow keys: press `alt` twice, and `E` `S` `D` `F` are arrows. While you type in a field, press `mic` twice for that. The chapter [Keys and touch](keys-and-touch.md) explains it.

If your city is not in the list of time zones, type a larger one nearby, or the country. The list has some 400 places, not every city.

## The PIN and the recovery code

The PIN is typed twice. Then HandOS offers a recovery code of 28 letters. Take it with **Make one**, write it on paper, and type its last four letters to show that you have it. The PIN counts only from then on.

Keep the paper away from the device. If you forget the PIN, the code is the only way back to what is locked, and nobody can look it up for you. Without a code, what is locked is then lost for good. [The lock and the recovery code](lock.md) says what is locked and what a PIN is worth.

You can go without a PIN. Then the vault and private notes lie open like everything else.

## The clock

The time comes from GPS or from the network, as soon as one of them knows it. GPS needs a view of the sky and some minutes. Until then the title bar shows **--:--**. To set the time by hand, open **Settings**, **Date & time**, and change **Set by** to **Hand**.

## A memory card

HandOS works without a card. Maps, music, books, pictures and files need one: FAT or exFAT, as cameras use it. Put it in and restart the device, because this version does not notice a card that comes later: hold the key at the side for two seconds and choose **Restart**. Put your things into these folders:

| Folder | What goes there |
|---|---|
| `Maps` | map files, see [Maps](maps.md) |
| `Books` | EPUB, FB2, text and Markdown |
| `Pictures`, `DCIM` | pictures |
| `Playlists` | playlists as M3U files |

Music may lie anywhere on the card.

## The battery

This version does not charge the battery. Charging stays switched off until the reading of the battery's temperature has been confirmed. While a USB cable is in, the device runs from it.
