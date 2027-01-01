# Checks that need a person

What no test and no camera can answer: hands, ears, another device, a walk, a week. Whoever finds such an open question adds a row. Only the owner fills in the result, with the date. "Blocks 1.0" means that HandOS is not called 1.0 before the row has a result.

Before you begin: sync, so that nothing can be lost. Report what differs from "Expect", however small.

## With hands and eyes

| No. | Do | Expect | Blocks 1.0 | Result |
| --- | --- | --- | --- | --- |
| 1 | Without the cable, let the device rest for a minute. Press a letter key. Rest again, then tap an icon. Rest again, then press the side key. | It answers each time, without a second try. | yes | |
| 2 | Hold the side key, choose **Switch off**, and wait for the page Switched off. Then press the side key. | It starts, with the right time and everything as before. | yes | |
| 3 | **Settings**, **Storage**, **Eject**. Take the card out, and put it in again. | The pages say that there is no card, then show it again. | yes | |
| 4 | Take the card out without Eject, while a book is open. | A message, nothing hangs. The book goes on once the card is in again. | yes | |
| 5 | In **Settings**, **About**, run the hardware test. | Each part is passed, or you can say why not. | yes | |
| 6 | Use it for a week as your only organiser. | You find your things without thinking, and nothing is lost. | yes | |
| 7 | With an empty spare card: **Settings**, **Storage**, **Format**. | It asks twice, and a PC can read the card afterwards. | no | |
| 8 | In **Pictures**, open a photograph. Bring it nearer with two fingers, and move it with one. The same on a map. | It follows your fingers, and is sharp a moment later. | no | |

## With ears

Plug in the headphones, but do not wear them before you have heard how loud it is.

| No. | Do | Expect | Blocks 1.0 | Result |
| --- | --- | --- | --- | --- |
| 10 | **Settings**, **Sound**: try the lowest volume, then go up. | A clean tone, without clicks at its beginning and end. | yes | |
| 11 | Play a song for ten minutes, and use other apps meanwhile. | No gaps and no noise. | yes | |
| 12 | Set an alarm for two minutes later, and lock the device. | It rings by sound and motor, and **Stop** ends it. | yes | |
| 13 | In Recorder, speak for a minute, and listen to it. | Clear, not too soft, nothing missing. | yes | |
| 14 | Switch on the screen reader, and open an app with closed eyes. | You know where you are. | no | |

## With another device

| No. | Do | Expect | Blocks 1.0 | Result |
| --- | --- | --- | --- | --- |
| 20 | Import the file that your OpenWrt router makes for a peer, and switch the VPN on. | It connects, and the router shows the peer. | no | |
| 21 | Log in to a server of yours, by password and by key. Use `vim` and `htop`. | All keys work, and nothing stays on the screen that should not. | yes | |
| 22 | Pair a Bluetooth keyboard. This needs a build with Bluetooth. | Typing works, also after both were off. | no | |
| 23 | Open the website with Safari, on a phone, and with a screen reader. | Readable, and the page Try can be used. | no | |
| 24 | Install from the website, and pull the cable out halfway. | The page says what to do, and the next try works. | yes | |
| 25 | In **Contacts**, open one and choose **Share…**. Look at the code with the camera of a phone. | The phone offers to keep the contact, and everything in it is right. | no | |

## Outside, and over days

| No. | Do | Expect | Blocks 1.0 | Result |
| --- | --- | --- | --- | --- |
| 30 | GPS on, outside, with a free sky. Record a track of half an hour. | A place within a few minutes, and a track that follows your way. | yes | |
| 31 | On the cable, open the page Battery of the hardware test. Warm the back of the device with your hands for ten minutes, never with more than that. | The battery's temperature rises by some degrees. | yes | |
| 32 | After 31, and once a version charges: charge it full, take the cable off, and use it a little each day. Write down the percentage each evening. | At least five days. | yes | |
| 33 | After 32: let the battery run down until the device switches off, and charge it again. | It warns first, switches off by itself, and everything is there again. | yes | |

Row 31 comes first because HandOS does not charge yet: it must be sure that it can feel the battery getting too warm.
