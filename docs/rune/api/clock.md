# clock
Time, days and alarms.
Words: time, date, timer, day, alarm

A *time* is a number of seconds. A *day* is a whole number too, one more each day, so `clock::today() - 1` is yesterday. Both belong to the time zone in Settings.

## clock::now() -> i64
The time now, in seconds.

```rune
let end = clock::now() + 240;
println!(
    "Tea is ready at {}",
    clock::hm(end),
);
```

## clock::today() -> i64
The number of the day today. Days can be compared and counted.

```rune
let yesterday = clock::today() - 1;
println!(
    "{}", clock::date(yesterday),
);
```

## clock::parts(time: i64) -> Object
Takes a time apart: `year`, `month`, `day`, `hour`, `minute`, `second` and `weekday`, where Monday is 1.
Gives: #{ year: 2026, month: 12, day: 24, hour: 10, minute: 41, second: 0, weekday: 4 }

```rune
let p = clock::parts(clock::now());
if p.weekday >= 6 {
    println!("Weekend");
}
```

## clock::time(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64
The time of a date, in seconds.

```rune
let party = clock::time(
    2027, 1, 1, 0, 0,
);
println!(
    "{} hours to go",
    (party - clock::now()) / 3600,
);
```

## clock::day(time: i64) -> i64
The number of the day in which a time lies.

```rune
let day = clock::day(
    clock::now() + 86400,
);
println!(
    "{}", day - clock::today(),
);
```

## clock::hm(time: i64) -> String
Hours and minutes as text, like "10:41", as chosen in Settings.

```rune
println!(
    "{}", clock::hm(clock::now()),
);
```

## clock::date(day: i64) -> String
A day as text, like "Thu 24 Dec", as chosen in Settings.

```rune
println!(
    "{}",
    clock::date(clock::today()),
);
```

## clock::length(seconds: i64) -> String
A length of time as text, like "4:12".

```rune
println!("{}", clock::length(252));
```

## clock::alarm(time: i64, text: String)
Rings at a time, like any alarm, also while the device sleeps.

```rune
clock::alarm(
    clock::now() + 240,
    "Tea is ready",
);
```

## clock::cancel()
Takes back all alarms and calls of [wake](clock::wake) that this app has set.

```rune
clock::cancel();
```

## clock::wake(time: i64) -> Result<()>
Calls the function `wake(s)` of your app at a time, without a screen. Use it for something short: look something up, show a [banner](ui::banner), set the next time. Gives an `Err` when the owner does not allow it.
Asks: wake
See: app

```rune
pub fn start() {
    #{ days: 0 }
}

pub fn view(s) {
    ui::page("Daily", [
        ui::text(s.days),
    ])
    .button("Start", begin)
}

fn begin(s) {
    clock::wake(
        clock::now() + 86400,
    )?;
}

pub fn wake(s) {
    s.days += 1;
    ui::banner("Another day");
    clock::wake(
        clock::now() + 86400,
    )?;
}
```
