# How an app works
Words: start, view, state, handler, launcher, main, example

An app is one file with up to three functions. HandOS calls them; the app itself never waits in a loop.

- `start()` gives the *state*: an object with all that the app remembers. It is called once, when nothing is saved yet.
- `view(s)` gets the state and gives the page to show. It is called at the start, after each handler, when the owner comes back to the app, and when a new day begins.
- `wake(s)` is called at a time set with [clock::wake](clock::wake), without a screen. Most apps do not need it.

```rune
pub fn start() {
    #{ n: 0 }
}

pub fn view(s) {
    ui::page("Counter", [
        ui::text(s.n).big(),
    ])
        .button("Count", count)
}

fn count(s) {
    s.n += 1;
}
```

## Handlers
`count` is a *handler*: a function that a button, a list or a key calls. Give its name without brackets. The first argument is always the state, then comes what happened, for example the number of the row. Change the state in place; the page follows by itself.

## The state is saved
HandOS saves the state after each handler, so there is no Save and nothing to load. It can hold numbers, text, true and false, lists and objects of these, but no functions, 28 KB in all: see [How large an app can be](limits). If you add a key to `start()` later, the old state does not have it: use [another version of the state](app-state), or make a duplicate (`sym` D in the list of projects), which begins with `start()`.

## Fields
`ui::number("Bill", "bill")` is a field that shows and changes `s.bill`. A form needs no handlers.

```rune
pub fn start() {
    #{ bill: 48.0, people: 2 }
}

pub fn view(s) {
    let people = s.people as f64;
    let each = s.bill / people;
    let text = format!(
        "{:.2}", each,
    );
    ui::page("Bill", [
        ui::number("Bill", "bill"),
        ui::number(
            "People", "people",
        ),
        ui::line(),
        ui::text("Each pays"),
        ui::text(text).big(),
    ])
}
```

## Things that take time
Questions, GPS and the web need `.await`, and the function that uses them is `async`. The page stays usable meanwhile. A `?` ends the handler if the owner cancels. See [Waiting](async).

```rune
pub fn start() {
    #{ names: [] }
}

pub fn view(s) {
    let rows = [];
    for name in s.names {
        rows.push(ui::row(name));
    }
    ui::page("Names", [
        ui::list(rows)
            .empty("Press Add."),
    ])
        .button("Add", add)
}

async fn add(s) {
    let name = ui::input(
        "Name", "",
    ).await?;
    s.names.push(name);
}
```

## A script
A file with `main` in place of `view` runs once and prints. Good for trying something out; most examples here are like that. `println!` also works inside an app: the text goes to Output.

```rune
pub fn main() {
    println!("Hello");
}
```
```output
Hello
```
See: start, ui, permissions, limits, mistakes
