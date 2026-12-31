# What is not there yet

HandOS is in development. This page is about the present version, on the device. The [status](../STATUS.md) for developers has every detail.

## What the device does not show yet

HandOS hides what it cannot do, so you will not find these. The pictures in this guide show some of them.

| Not there | What it means for you |
|---|---|
| **Messages** | No messages by mesh. The radio listens and never transmits. A message that it hears for you waits until this app is there, and its sender gets no answer. |
| **Radio region** | Neither this setting nor the name on the mesh, as that radio does not transmit. It listens where MeshCore is in the United States, on 910.525 MHz; elsewhere it hears nothing. |
| **Sleep** | The device stays awake. Lock it, or switch it off. |
| **Storage mode…** | Nothing to prepare the device for months in a drawer. |
| **Card reader** | A computer cannot see the card by USB. Take it out. |
| **Eject** and **Format…** | Do both with a computer. Do not take the card out while it is written to. |
| **Updates** | No updates by themselves. |
| **Save to card** | The report of a crash can be read, not stored. |
| **Send by mesh…** | Nothing can be sent from Files or Notes. |
| **Movement** | The speed of moving pictures is fixed. |
| **Large text** | There is one size of text. |
| **Vibrate** | The motor cannot be switched off by itself. |

## There, but hardly tried

These are in the firmware and work in the simulator. On the device they have not run at all, or only for a moment:

- joining a Wi-Fi network, and the time from the network
- the terminal: it was tried with SSH servers in the simulator, and not on the device
- the music player: it ran, but nobody has listened to it yet
- a card that is put in or taken out while the device runs: it looks for it every few seconds while you use it, and tells you
- the recorder: it is there, but nothing has been recorded on the device yet
- fetching a map by Wi-Fi
- the LoRa radio: it listens for others nearby while **LoRa mesh** is on in **Radios**. Nobody has seen it hear one yet
- the sync with a computer: it worked with a few entries made for the trial, see [Backup](backup.md). There is no other backup of what is in the device
- **Battery saver**: whether it comes in time shows only when a battery runs low
- recording a track, and your position on a map

## Not on this device

- A light for the screen. The display is paper: read it by daylight or a lamp. Only the keys can shine.

## Not in the firmware

- Charging the battery. It stays off until the reading of the battery's temperature has been confirmed.
- Bluetooth and the phone.

## What nobody promises

The lock was looked at closely, and its limits are written down in [Lock](lock.md). Nobody outside of the project has examined it. Do not trust it with something that would harm you if it came out.
