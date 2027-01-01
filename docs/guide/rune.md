# Your first app

You can write small apps on the device, in a language called Rune. They look and work like the others. This chapter makes one that divides a bill, changes it, and puts it into Home. It takes ten minutes and no computer.

![Your apps](../../design/screens/r01-projects.png)

## Projects

1. In Home type `r` `u` and press `⏎`. The app **Rune** opens.
2. Press `sym` `N` for **New**.
3. Choose **Form**: tap it, or press `mic` twice and then `D`. Press `⏎`. The name Tip can stay.

![A new app](../../design/screens/r02-new-project.png)

The other templates are worth a look later: a list to tick, a drawing, a timer, a map. Each is a whole app that you can change.

| Keys | What they do |
|---|---|
| `sym` `N` | **New**, while the list is empty; later there is a button |
| `sym` `S` | **Samples**: apps that come with HandOS |
| `sym` `R` | **Run** |
| `sym` `D` | **Duplicate**, before you try something daring |
| `sym` `E` | **Rename…** |
| `sym` `H` | **Versions**: go back to an older one |
| `sym` `P` | **Add to launcher…** |
| `sym` `T` | **Delete** |

## The editor

The program is on the screen now.

![The editor](../../design/screens/r03-editor.png)

Press `sym` `R` for **Run**. The app is there: change the bill, and the sum follows. `⌫`, outside of a field, comes back to the text.

An app has two parts. `start` says what it remembers, here a bill, a tip and a number of people. `view` says what the page shows. HandOS calls `view` again whenever something has changed, so there is nothing to refresh and nothing to save.

Now change something. Go to the line `let each = …`: `mic` twice, `D` until you are there, `R` for its end. Press `⏎`. Type:

```rune
    let all = s.bill + tip;
```

Then go to the end of the line with `for each` in the same way, press `⏎` and type:

```rune
        ui::text(format!("{:.2} in all", all)),
```

The editor writes the closing brackets and some of the semicolons for you, so look before you type them. Run it again. Below the sum for each stands what all pay together. If you mistyped something, nothing starts: the caret goes to the mistake, and the line below says what is wrong.

![A mistake](../../design/screens/r08-error.png)

| Keys | What they do |
|---|---|
| `sym` `R` | **Run** |
| `sym` `E` | **Next error** |
| `sym` `Z` | **Undo**; with `Y` in place of `Z` it is done again |
| `sym` `L` | **Look up word**: what a function does |
| `sym` `T` | **Tidy**: puts the lines in order |
| `sym` `W` | **Sideways**: longer lines |
| `sym` `F` | **Find, replace…**; `⏎` goes on to the next place, `shift` `⏎` back |
| `sym` `G` | **Go to function…**; digits lead to the line with that number |
| `sym` `P` | **Add to launcher…** |

`start` runs only the first time: after that the app goes on with what it has saved. If you have changed `start`, press `sym` `O` for **Output**, there `sym` `D` for **Clear data…**, and run it again.

`mic` and then a letter types signs such as `{` and `=>`. The editor closes brackets by itself.

## Into Home

Press `sym` `P` for **Add to launcher…**. Choose an icon, or draw one, and press **Add**.

![Adding an app](../../design/screens/r15-add.png)

The app now stands in Home with the others. On its pages a small diamond in the title says that it is one of yours and not a part of HandOS. If you change it later and it fails, Home goes on with the last version that worked.

## Your app in the launcher

| Keys | What they do |
|---|---|
| `sym` `E` | **Edit this app** |
| `sym` `I` | **About, access…**: what it may do |
| `sym` `D` | **Clear data…**, on the page **About, access…**: starts it as if it were new |

## What an app may do

By itself an app sees nothing of yours. If it wants the calendar, your position or the network, HandOS asks you the first time. You can take it back on the page **About, access…**.

![An app asks](../../design/screens/r17-permission.png)

### Files, recordings and messages

After you have allowed it, an app can ask for three things that you do yourself each time. HandOS shows a page for it, with its own black line at the top, and the app gets only what comes of it.

![An app wants a file](../../design/screens/r27-app-file.png)

| The app | What you do |
|---|---|
| wants a file or a folder | You choose it on the card. The app gets that one and sees nothing else; files of a folder it can read until it is closed. Only texts up to 32 KB can be opened. |
| saves a file | You choose where, and may change the name. What is there already stays: the new file gets a number. |
| records | You see the level and the time. **Stop** ends it, and so do the lock, a call, and leaving the app; 10 minutes are the most. The recording is in **Recorder** too, and only you can delete it there. |
| writes a message | You may change it and choose who gets it. It goes only if you press **Send**, or `shift` `⏎`. |

![An app records](../../design/screens/r28-app-records.png)

## Apps from other people

HandOS never says that an app is safe. An app from somebody else has what you allow it, and a mistake in HandOS could give it more.

An app comes as a file that ends in `.rn`. Put it on the card and open it in **Files**. The page **New app** says what it can ask for. **Read it** shows its text, **Keep** puts it into **Rune**, and nothing has started yet. If you leave the page without **Keep**, nothing of it stays.

![An app from the card](../../design/screens/r24c-from-card.png)

If you have that app already, the button is **Update**. A file cannot prove who made it: say yes only if you know where it is from, as the new one gets the data of the old one.

Before you start one:

1. Read it. The text is always there. Or run it only if it comes from somebody to whom you would lend the unlocked device.
2. Refuse what it does not need, above all the network together with anything personal.
3. Type your PIN only where the line at the top is black from edge to edge, with a hand and "HandOS". An app can draw everything below that line, also a page that looks like the lock, but never the line.

| At the top | Who speaks |
|---|---|
| Black from edge to edge, with a hand | HandOS asks you something |
| A black name | A page of HandOS; with a diamond, an app of yours |
| A white name with a person | An app from somebody else |

![An app from somebody else asks something](../../design/screens/r17b-app-asks.png)

In Home and in the list of the last apps such an app has a person in the corner of its picture. Its page, **About, access…**, says where it came from, and whether it was changed on this device. **Make it mine** in the editor takes the marks away: only for what you have read.

An app that does not let you go: press `sym`, then hold `⌫`. Or hold its name at the top, and choose **Home**. Both work whatever the app does.

## Giving an app away

On the page **About, access…** of an app of yours, `sym` `S` is **Save to card**. It writes a file into the folder `Apps`: the text of the app, its name and its picture, and what it may ask for. What the app has saved is not in it. What you wrote into the text yourself is, so look for names and passwords there. The app has to have run once since you last changed it.

## Apps that come with HandOS

Six small apps are in the firmware. In the app **Rune** press `sym` `S` for **Samples** while the list is empty; later it is a button of the page **New**. Choose one and press `⏎`: it is in Home then, and it is yours, with its whole text. Change what you like. If it goes wrong, delete it and take a fresh one.

![Samples](../../design/screens/r02b-samples.png)

| App | What it does |
|---|---|
| Tip | Divides a bill among several people, and rounds as you wish. |
| Habits | You tick what you did today. It says for how long you have kept it up. |
| Weather | Now and the next days, from a server that you name. |
| Tables | Shows CSV files of the card, as spreadsheets save them, and finds rows. A row can go out as a message. |
| Track | Measures a walk while it is open, and reads tracks in GPX from files that you give it. |
| Mines | The game with the hidden mines, by finger or keys. |

An app asks before it uses your position, your files or the network, as any other does.

### The server for Weather

No server is built in, so that nobody learns where you are without your choice. Under its button Set up you type the name of one that answers as the free program Open-Meteo does, and that has a certificate:

| You have | You type |
|---|---|
| Open-Meteo on a server of your own | `weather.example.org` |
| The same under another path | `example.org/weather` |
| A service that wants a key | `weather.example.org?apikey=your-key` |

It asks only when you press Update. The server learns the place, rounded to about 10 km, and your internet address. What it has to answer stands in [the folder of the app](../../apps/weather/README.md).

## Going on

The button **Reference** has the whole language and all functions, with examples, and needs no network. The same pages are in [the folder of the reference](../rune/README.md). Good first pages are [How an app works](../rune/language/app.md) and [Mistakes](../rune/language/mistakes.md).
