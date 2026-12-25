# Waiting: async and await
Words: async, await, future, select, wait, time, background

What takes time, like a question, GPS or the web, gives a *future*: a promise of a value. `.await` waits for it. This is only possible in an `async` function. Meanwhile HandOS goes on and the page stays usable.

```rune
pub fn start() {
    #{ text: "Nothing yet" }
}

pub fn view(s) {
    ui::page("Fetch", [
        ui::text(s.text),
    ])
        .button("Fetch", fetch)
}

async fn fetch(s) {
    let r = http::get(
        "https://example.org/tree",
    ).await?;
    s.text = r.text;
}
```

- Your own `async` functions need `.await` too. Without it nothing happens: a frequent mistake.
- `?` behind `.await` ends the function if it was cancelled or failed.
- While one handler waits, others can run and change the state. Look at it again after `.await`.

```rune
async fn double(n) {
    n * 2
}

pub async fn main() {
    println!(
        "{}", double(4).await,
    );
}
```
```output
8
```

## Several at once
`future::join` waits for all of them. `select` takes the first one that is ready.

```rune
use std::future;

async fn double(n) {
    n * 2
}

pub async fn main() {
    let (a, b) = future::join(
        (double(1), double(2)),
    ).await;
    println!("{a} {b}");
    let first = select {
        n = double(5) => n,
        default => 0,
    };
    println!("{first}");
}
```
```output
2 4
10
```
See: errors, app, std::future
