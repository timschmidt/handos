# Hardware

The LilyGO T-Deck Pro is a small handheld with e-paper, touch and a keyboard, built around an ESP32-S3. This page says what is in it, what HandOS does with each part, and what was seen to work on a real one. HandOS is not by LilyGO.

## Which device

HandOS runs on one device so far: **a V1.1 board of the audio model.** Nothing else was tried.

- **Audio or 4G.** The two models look alike. The audio model has a socket for headphones, the 4G model a modem and a place for a SIM card. No device has both, as the two share their pins. HandOS asks which one you have.
- **V1.0 or V1.1.** The boards differ in some pins. HandOS finds out which one it is on. It was never started on a V1.0.

## The main parts

- Processor: ESP32-S3 with two cores, 512 KB of fast memory, 8 MB of slower memory, 16 MB of flash
- Screen: e-paper with 240 × 320 dots, 3.1 inches
- Keyboard: 35 keys, with a light below them
- Battery: 1400 mAh, by the maker

## Part by part

“Tried” is what was seen on that one device.

| Part | What HandOS does with it | Tried |
|---|---|---|
| **E-paper** (UC8253) | Everything you see. A driver of its own draws 30 pictures a second | Yes, measured |
| **Touch** | Taps, drags and holds. Every action has a key too | Yes |
| **Keyboard** (TCA8418) | Typing, shortcuts, arrows | Yes |
| **Light of the keys** | On while you use it, or never, as you choose | Yes |
| **Light of the screen** | None was found on this device. Read by daylight or a lamp | There is none |
| **Wi-Fi** | Time, messages, terminal, maps, the web for your own apps | Yes, in one network. Not with WPA3 alone |
| **Bluetooth LE** | Keyboards, in a special build only | With a computer that played one |
| **LoRa** (SX1262) | Listens to MeshCore. It cannot send: that code is not in the firmware | It has heard one packet. A build of its own has sent three for a test, and nobody knows how far they went |
| **GPS** (MIA-M10Q) | Position, tracks, time | Satellites heard. No track recorded yet |
| **Memory card** | Maps, music, books, pictures, files, backups; FAT32 and exFAT | Yes, with one card. Formatting one was not |
| **Sound** (PCM5102A, audio model) | Music, alarms, a screen reader, through headphones; the board has no speaker | It ran, nobody has listened |
| **Microphone** | Recorder | Nothing recorded yet |
| **Motion sensor** (BHI260AP) | Steps, light on pick-up | It wakes the device. Steps were not checked |
| **Motor** | Alarms, and apps of your own | Yes |
| **Charger** (BQ25896) | HandOS lowers its limits first of all, as the chip's own are too high for this battery. **It does not charge yet** | The limits, yes |
| **Battery gauge** (BQ27220) | Charge, use by app | Yes |
| **USB** | Power, sync with a computer, installing | Yes. Not as a card reader |
| **Modem** (A7682E, 4G model) | Calls and text messages, in a special build only | Not on any device |

## What to know before you buy or install

- There is no release yet, and **the present firmware does not charge the battery.** While a cable is in, the device runs from it.
- How long the battery lasts with HandOS is not measured.
- The device has no clock that runs without its battery. The time comes back by GPS or Wi-Fi.
- Whoever copies the memory with a cable can read what is not encrypted. [The lock](../../docs/guide/lock.md) says what is.

More details, with pins and addresses, are in the [plan](../../docs/PLAN.md#hardware); what was measured is in the [status](../../docs/STATUS.md).
