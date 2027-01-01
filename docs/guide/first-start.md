# The first start

HandOS asks four things. Each can be skipped with **Skip** and changed later in **Settings**. **Back** goes one step back.

| Step | What it decides |
|---|---|
| **Clock and units** | 12 or 24 hours, km or miles, °C or °F, and the first day of the week. |
| **Time zone** | Open the line **Not set** and type a city or a country. Summer time then comes by itself. |
| **Model** | **Audio** or **4G**. They look alike to HandOS. Look at the device: the first has a socket for headphones, the second a place for a SIM card. |
| **PIN** | Four to eight digits. More about it below. |

A later version will also ask for the region and the name of the LoRa radio. In this one that radio only listens, so it does not ask.

![A step of the first start](../../design/screens/11-setup.png)

The first step also has a button with **English** on it, at the lower left: it asks for the language.

## The language

HandOS speaks English, German and French: **Deutsch** and **Français**. Choose at the first start, or later in **Settings**, **Language & region**, **Language**. The pages change at once. From German to French, or back, it changes with the next start, and a line says so.

- Names of months and days and the order of a date follow the language. 12 or 24 hours, km or miles, and the decimal sign stay what you set on the same page.
- In Home and in the search you can also type the English name of an app.
- The voice of **Speak the screen** knows only English. While it is on, all pages are English.
- Some things stay English in every language: this guide, the names of countries, the [reference of Rune](rune.md), what your own apps say, and reports for developers.
- German and French lie beside your own apps in the memory of the device. If that part is missing or from another version, the pages are English and a line says so. Installing the last update again brings it back.

How to type ä, é or ß: [Keys and touch](keys-and-touch.md#letters-with-accents).

## Choosing a line

Tap it, or go up and down with the arrows and press `⏎`. This keyboard has no arrow keys: press `alt` twice, and `E` `S` `D` `F` are arrows. While you type in a field, press `mic` twice for that. The chapter [Keys and touch](keys-and-touch.md) explains it.

The list has some 400 places and 260 more big cities. If yours is one of these, the line below it says whose clocks it has: Boston has those of New York, and **Date & time** then shows New York. If a city is not found, type a larger one nearby, or the country; of a large country the usual zones come first.

## The PIN and the recovery code

The PIN is typed once here, and you see what you type. Then HandOS shows a recovery code of 28 letters. Write it on paper, and type its last four letters to show that you have it. The PIN counts only from then on.

Keep the paper away from the device. If you forget the PIN, the code is the only way back to what is locked, and nobody can look it up for you. Without a code, what is locked is then lost for good. [The lock and the recovery code](lock.md) says what is locked and what a PIN is worth.

You can go without a PIN. Then the vault and what is private lie open like everything else.

## The clock

The time comes from GPS or from the network, as soon as one of them knows it. GPS needs a view of the sky and some minutes. Until then the title bar shows **--:--**. To set the time by hand, open **Settings**, **Date & time**, and change **Set by** to **Hand**.

## A memory card

HandOS works without a card. Maps, music, books, pictures and files need one: FAT or exFAT, as cameras use it. You can put it in while the device runs: within a few seconds it says **Card ready**. Put your things into these folders:

| Folder | What goes there |
|---|---|
| `Maps` | map files, see [Maps](maps.md) |
| `Books` | EPUB, FB2, text and Markdown |
| `Pictures`, `DCIM` | pictures |
| `Playlists` | playlists as M3U files |

Music may lie anywhere on the card.

Before you take it out: **Settings**, **Storage**, **Eject**. HandOS writes down what is left, closes what is open and then says **You can take the card out**. If music plays or a book is open it asks first, and it keeps your places. While you record sound or a track, copy a file, or a computer sends one, it says so and keeps the card. After that it leaves the card alone until you put one in again, press **Use it again** on the same page, or restart.

**Format…** on the same page makes the card empty. Everything on it is lost: music, books, maps, pictures, recordings, tracks and all other files, those in the trash too. HandOS asks twice, and keeps the card if something is being recorded or copied. Nothing but your own hand can start it: no app, and no computer. A card up to 32 GB gets FAT32, a larger one exFAT, so that computers and cameras can read it. It takes up to half a minute. Leave the card in until it says **The card is empty now**. If you pull it out before, the card cannot be read; put it in and format it again.

## The battery

This version does not charge the battery. Charging stays switched off until the reading of the battery's temperature has been confirmed. While a USB cable is in, the device runs from it.

On battery the device sleeps by itself, from three seconds after the last key or touch. You see nothing of it: the picture stays, the clock goes on, and alarms and timers ring. A key, a finger or the side key wakes it. If a finger does not, press a key. It stays awake while a USB cable is in, and while Wi-Fi, GPS, sound, a recording or a game is on.

When 15 % are left, the **Battery saver** comes on by itself and a message says so. Wi-Fi, GPS and the light of the keys go off, and moving pictures get slower. Tap the message to open the page of the battery: there you can end it. You can also switch Wi-Fi or GPS on again by itself. It ends by itself at 18 %, or when a USB cable is in. You can switch it on at any time; then it stays until you end it.

**Settings**, **Power** shows how full the battery was in the last two days, and **History** a week, with what was on below it. How long it lasts is worked out from what really went out of the battery in the last 24 hours without a cable. Until one percent has gone that way it says **Not measured yet**. Take it as a hint: what the device needs asleep is too little for its gauge to count, so a small amount for each hour is added by the data sheets.

At 3 % the device stores everything and says **Charge it now**. It does not switch itself off yet, and runs until the battery is empty. What you had typed before is kept.
