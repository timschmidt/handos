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
| `sym` `Z` | **Undo** |
| `sym` `L` | **Look up word**: what a function does |
| `sym` `T` | **Tidy**: puts the lines in order |
| `sym` `W` | **Sideways**: longer lines |
| `sym` `F` | **Find, replace…** |
| `sym` `P` | **Add to launcher…** |

`start` runs only the first time: after that the app goes on with what it has saved. If you have changed `start`, press `sym` `O` for **Output**, there `sym` `D` for **Clear data…**, and run it again.

`mic` and then a letter types signs such as `{` and `=>`. The editor closes brackets by itself.

## Into Home

Press `sym` `P` for **Add to launcher…**. Choose an icon, or draw one, and press **Add**.

![Adding an app](../../design/screens/r15-add.png)

The app now stands in Home with the others. If you change it later and it fails, Home goes on with the last version that worked.

## Your app in the launcher

| Keys | What they do |
|---|---|
| `sym` `E` | **Edit this app** |
| `sym` `I` | **About, access…**: what it may do |
| `sym` `D` | **Clear data…**, on the page **About, access…**: starts it as if it were new |

## What an app may do

By itself an app sees nothing of yours. If it wants the calendar, your position or the network, HandOS asks you the first time. You can take it back on the page **About, access…**.

![An app asks](../../design/screens/r17-permission.png)

## Apps from other people

HandOS never says that an app is safe. An app from somebody else has what you allow it, and a mistake in HandOS could give it more. So:

1. Read it. The text is always there. Or run it only if it comes from somebody to whom you would lend the unlocked device.
2. Refuse what it does not need, above all the network together with anything personal.
3. Never type your PIN while such an app is open.

## Going on

The button **Reference** has the whole language and all functions, with examples, and needs no network. The same pages are in [the folder of the reference](../rune/README.md). Good first pages are [How an app works](../rune/language/app.md) and [Mistakes](../rune/language/mistakes.md).
