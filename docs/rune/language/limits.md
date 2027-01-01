# How large an app can be
Words: limit, size, memory, large, many, full, most, kilobyte, KB, too large

A KB is 1024 letters without accents. Few apps come near these numbers.

## What it keeps
- the *state*: 28 KB, together. A number takes 9 bytes, a text its letters and 3 more, and each object also the names of its keys, every time. So 1000 numbers are 9 KB.
- the app's folder, for [store](store::set): 32 files, together 128 KB

HandOS says when the state is nearly full, and Output names the largest part of it. If the state gets larger than 28 KB, the app stops, and what was saved last stays. Put a long list into the store, or drop old entries:

```rune main
let days = [];
for day in 0..500 {
    days.push(day);
    if days.len() > 100 {
        days.remove(0);
    }
}
println!("{}", days.len());
```
```output
100
```

## The program
- its text: 32 KB, about 1200 lines
- memory while it runs: 1.5 MB, together with the program itself
- one handler may work for 5 seconds; then HandOS asks the owner, and after 40 seconds it ends the app. Waiting with `.await` does not count.
- 8 handlers can wait at the same time

## A page
- 64 parts, with 1000 rows in each list
- 3 buttons, 6 lines in the menu, 6 in the menu of a row, 5 tabs
- 100 values to choose from in [ui::pick](ui::pick) and [choice](ui::Page::choice)
- 512 letters in a [field](ui::field)
- 500 pins and 4000 points of a track on a [map](ui::map); of a longer track some points are left out
- 62 KB for all texts and drawings of the page
- 16 pages on top of each other with [nav::open](nav::open)

## The web
- 8 KB to send with [http::post](http::post)
- 3 requests at the same time

## Files, sound and messages
- 32 KB in a [file](files::open) of the card, and only text
- 200 names from a [folder](files::folder)
- 10 minutes in a [recording](mic::record)
- 4 KB in a [message](messages::write); the way that it goes may allow less, and then the owner shortens it
- one of these at a time
See: app, store, ui
