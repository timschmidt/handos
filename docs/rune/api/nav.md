# nav
Other pages of your app, and other apps.
Words: navigation, page

## nav::open(view: fn(s))
Opens another page of the app on top of this one. Your function gets the state and gives a page back, like `view`. The way back is always there.
See: ui::page

```rune
pub fn start() {
    #{ name: "Ada" }
}

pub fn view(s) {
    ui::page("Hello", [
        ui::text(s.name),
    ])
    .button("Edit", edit)
}

fn edit(s) {
    nav::open(form);
}

fn form(s) {
    ui::page("Edit", [
        ui::field("Name", "name"),
    ])
}
```

## nav::open_with(view: fn(s, value), value: any)
Like [nav::open](nav::open), and gives a value to the page: for example the number of the row that was opened.

```rune
pub fn start() {
    #{ names: ["Ash", "Birch"] }
}

pub fn view(s) {
    let rows = [];
    for name in s.names {
        rows.push(ui::row(name));
    }
    ui::page("Trees", [
        ui::list(rows).open(show),
    ])
}

fn show(s, i) {
    nav::open_with(tree, i);
}

fn tree(s, i) {
    ui::page("Tree", [
        ui::text(s.names[i]),
    ])
}
```

## nav::back()
Goes one page back. It can be given to a button as it is.

```rune
pub fn start() {
    #{}
}

pub fn view(s) {
    ui::page("First", [])
        .button("Next", next)
}

fn next(s) {
    nav::open(second);
}

fn second(s) {
    ui::page("Second", [])
        .button("Done", nav::back)
}
```

## nav::app(name: String)
Opens another app by its name in the launcher.

```rune
nav::app("Calendar");
```
