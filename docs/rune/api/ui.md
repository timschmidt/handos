# ui
What is on the screen: pages, lists, fields, buttons and drawings.
Words: screen, widget, button, form, page

An app says what its page looks like, and HandOS draws it. `view(s)` gives a [page](ui::page) back; it is called again after each handler. A *handler* is a function of yours that a part calls. It is given by its name, without brackets: `.button("Add", add)`.

The owner may have chosen large text. The letters of texts, rows and labels are larger then, and fewer rows fit, without a change in your app. Only what a [canvas](ui::canvas) draws keeps its size.

Fields name their place in the state: `ui::number("Bill", "bill")` shows and changes `s.bill`. See [How an app works](app).

## ui::page(title: String, parts: Vec) -> Page
A page: the title tab and a list of parts, from top to bottom, 64 at most. The page scrolls if the parts need more room. Parts may come and go while the owner types: a field with the same `key` stays the same field.
See: app, ui::Page::button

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

## type ui::Page
What [ui::page](ui::page) gives, and what `view` must give back. Its functions add to it and give it back again, so they can be put one behind the other.

## ui::Page::button(text: String, call: fn(s)) -> Page
A button in the command bar at the bottom, three at most. The first one is also pressed by Enter if nothing else wants that key.

The buttons also stand in the menu, with a letter for the keyboard. You need not add them there. If the menu has more than six lines, the first buttons are left out of it.

```rune
pub fn start() {
    #{ on: false }
}

pub fn view(s) {
    let word = if s.on {
        "On"
    } else {
        "Off"
    };
    ui::page("Lamp", [
        ui::text(word).big(),
    ])
        .button("Switch", change)
}

fn change(s) {
    s.on = !s.on;
}
```

## ui::Page::menu(text: String, call: fn(s)) -> Page
A line in the menu, for what is not needed all the time, six at most. HandOS chooses the letter for it.

```rune
pub fn start() {
    #{ n: 100 }
}

pub fn view(s) {
    ui::page("Points", [
        ui::text(s.n),
    ])
        .menu("Start again", again)
}

async fn again(s) {
    let yes = ui::ask(
        "Forget them?", "Forget",
    ).await;
    if yes {
        s.n = 0;
    }
}
```

## ui::Page::choice(key: String, values: Vec) -> Page
The pop-up at the right of the command bar. The chosen text is kept in the state under `key`.

```rune
pub fn start() {
    #{ show: "All" }
}

pub fn view(s) {
    ui::page("Books", [
        ui::text(
            `You see: ${s.show}`,
        ),
    ])
        .choice("show", [
            "All", "Read", "New",
        ])
}
```

## ui::Page::tabs(key: String, texts: Vec) -> Page
Tabs under the title, five at most. The number of the open one is kept in the state under `key`; the first is 0.

```rune
pub fn start() {
    #{ tab: 0 }
}

pub fn view(s) {
    let part = match s.tab {
        0 => ui::text("Today"),
        _ => ui::text("All days"),
    };
    ui::page("Diary", [part])
        .tabs("tab", [
            "Today", "All",
        ])
}
```

## ui::Page::key(call: fn(s, key)) -> Page
Calls your function for keys that nothing else takes. The key comes as text: a letter or sign as it is, else `"space"`, `"enter"`, `"backspace"`, `"up"`, `"down"`, `"left"`, `"right"`, `"page-up"` or `"page-down"`.

The device has no arrow keys. They come from E, S, D and F for up, left, down and right, but only while `alt` is locked by pressing it twice. In a game take the letters too: `"up" | "e" => up(s)`.

The back key comes to your function as well, as `"backspace"`, and then does not leave the app; only `sym` and then the back key still does. On a page that lies on another one, `"backspace" => nav::back()` gives it back.
Words: arrow, arrows, keyboard, game

```rune
pub fn start() {
    #{ last: "none" }
}

pub fn view(s) {
    ui::page("Keys", [
        ui::text(s.last).big(),
    ])
    .key(pressed)
}

fn pressed(s, key) {
    s.last = key;
}
```

## ui::Page::every(ms: i64, call: fn(s)) -> Page
Calls your function again and again while the page is shown. The time is in milliseconds, 33 at the least. It stops when the page is left; for a time when the app is closed see [clock::wake](clock::wake).

```rune
pub fn start() {
    #{ n: 10 }
}

pub fn view(s) {
    ui::page("Down", [
        ui::text(s.n).big(),
    ])
    .every(1000, tick)
}

fn tick(s) {
    if s.n > 0 {
        s.n -= 1;
    }
}
```

## ui::list(rows: Vec) -> List
A list of [rows](ui::row) with focus, scrolling, and look-up by typing the first letters. It can have 1000 rows.
Words: example
See: ui::row, ui::List::open, vectors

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
        ui::list(rows),
    ])
}
```

## type ui::List
What [ui::list](ui::list) gives.

## ui::List::open(call: fn(s, row)) -> List
Calls your function when a row is opened with Enter or a tap. It gets the number of the row; the first is 0.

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
    nav::open_with(
        tree, s.names[i],
    );
}

fn tree(s, name) {
    ui::page(name, [
        ui::text("A tree."),
    ])
}
```

## ui::List::tick(call: fn(s, row)) -> List
Calls your function when a row is ticked with space or a tap on its box. The box itself comes from [ticked](ui::Row::ticked); change the state and it follows.

```rune
pub fn start() {
    #{
        todo: [#{
            name: "Water plants",
            done: false,
        }],
    }
}

pub fn view(s) {
    let rows = [];
    for t in s.todo {
        rows.push(
            ui::row(t.name)
                .ticked(t.done),
        );
    }
    ui::page("To do", [
        ui::list(rows).tick(flip),
    ])
}

fn flip(s, i) {
    let t = s.todo[i];
    t.done = !t.done;
}
```

## ui::List::menu(text: String, call: fn(s, row)) -> List
A line in the menu of a row, which opens when the row is held.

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
        ui::list(rows)
            .menu(
                "Delete", delete,
            ),
    ])
}

fn delete(s, i) {
    s.names.remove(i);
}
```

## ui::List::empty(text: String) -> List
What the list says when it has no rows. Tell what to do next.

```rune
pub fn start() {
    #{ names: [] }
}

pub fn view(s) {
    let list = ui::list([])
        .empty("No names yet.");
    ui::page("Names", [list])
        .button("Add", add)
}

async fn add(s) {
    let name = ui::input(
        "Name", "",
    ).await?;
    s.names.push(name);
}
```

## ui::row(text: any) -> Row
A row of a [list](ui::list).

```rune
pub fn start() {
    #{}
}

pub fn view(s) {
    ui::page("Fruit", [ui::list([
        ui::row("Apples").value(4),
        ui::row("Pears").value(2),
    ])])
}
```

## type ui::Row
What [ui::row](ui::row) gives.

## ui::Row::sub(text: any) -> Row
A second, smaller line under the text of the row.

```rune
let row = ui::row("Ash")
    .sub("in the garden");
```

## ui::Row::value(text: any) -> Row
Text at the right end of the row, for example a number.

```rune
let row = ui::row("Apples")
    .value(4);
```

## ui::Row::icon(name: String) -> Row
A small picture in front of the row, by its name in the HandOS set. There are: `back`, `forward`, `up`, `down`, `menu`, `more`, `add`, `remove`, `close`, `check`, `find`, `send`, `trash`, `edit`, `share`, `locate`, `layers`, `download`, `play`, `pause`, `prev`, `next`, `record`, `stop`, `call`, `keyboard`, `lock`, `star`, `folder`, `file`, `person`, `place`, `alert`, `erase`, `repeat`.
Words: icon, icons, picture, symbol, trash, star, folder

```rune
let row = ui::row("Home")
    .icon("place");
```

## ui::Row::ticked(yes: bool) -> Row
Gives the row a box, with a tick in it or without. [List::tick](ui::List::tick) tells you when it is pressed.

```rune
let row = ui::row("Water plants")
    .ticked(true);
```

## ui::Row::bold() -> Row
Makes the text of the row bold, for example for what is new.

```rune
let row = ui::row("New message")
    .bold();
```

## ui::field(label: String, key: String) -> Part
A line of text that the owner can change. It is kept in the state under `key`.

```rune
pub fn start() {
    #{ name: "" }
}

pub fn view(s) {
    ui::page("Hello", [
        ui::field(
            "Your name", "name",
        ),
        ui::text(
            `Hello ${s.name}`,
        ),
    ])
}
```

## ui::number(label: String, key: String) -> Part
A field for a number. The digit keys need no `alt` in it. The field keeps the kind of number that it finds in the state: start with `0.0` if decimals are wanted, with `0` if not.
See: numbers

```rune
pub fn start() {
    #{ miles: 1.0 }
}

pub fn view(s) {
    let km = s.miles * 1.609;
    let text = format!(
        "{:.1} km", km,
    );
    ui::page("Miles", [
        ui::number(
            "Miles", "miles",
        ),
        ui::text(text).big(),
    ])
}
```

## ui::switch(label: String, key: String) -> Part
A switch for true or false.

```rune
pub fn start() {
    #{ loud: true }
}

pub fn view(s) {
    ui::page("Sound", [
        ui::switch("Loud", "loud"),
    ])
}
```

## ui::slider(label: String, key: String, from: i64, to: i64) -> Part
A number between two others, changed with a slider or the arrow keys.

```rune
pub fn start() {
    #{ tip: 10.0 }
}

pub fn view(s) {
    ui::page("Tip", [
        ui::slider(
            "Tip, %", "tip", 0, 30,
        ),
    ])
}
```

## ui::pick(label: String, key: String, values: Vec) -> Part
One of a few texts. The chosen one is kept in the state under `key`.

```rune
pub fn start() {
    #{ size: "Small" }
}

pub fn view(s) {
    ui::page("Shirt", [
        ui::pick("Size", "size", [
            "Small", "Large",
        ]),
    ])
}
```

## ui::text(what: any) -> Part
Text, a number, or any other value but `()`: write `""` for an empty line.

```rune
pub fn start() {
    #{}
}

pub fn view(s) {
    ui::page("Words", [
        ui::text("Large").big(),
        ui::text("Bold").bold(),
        ui::text("Small").small(),
    ])
}
```

## type ui::Part
A field, a text or another simple part of a page. The functions here are for [texts](ui::text).

## ui::Part::big() -> Part
Shows a [text](ui::text) in the large font, for the one thing that matters.

```rune
let part = ui::text("12:45").big();
```

## ui::Part::bold() -> Part
Shows a [text](ui::text) in bold letters.

```rune
let part = ui::text("Total")
    .bold();
```

## ui::Part::small() -> Part
Shows a [text](ui::text) in small letters, for remarks.

```rune
let part = ui::text("for each")
    .small();
```

## ui::line() -> Part
A thin line between two parts.

```rune
pub fn start() {
    #{}
}

pub fn view(s) {
    ui::page("Bill", [
        ui::text("4 teas"),
        ui::line(),
        ui::text("8.00"),
    ])
}
```

## ui::progress(part: number, whole: number) -> Part
A bar that is filled up to `part` of `whole`.

```rune
pub fn start() {
    #{ read: 120, pages: 300 }
}

pub fn view(s) {
    ui::page("Book", [
        ui::progress(
            s.read, s.pages,
        ),
    ])
}
```

## ui::map(place: any) -> Map
A map with `place` in the middle. A place is an object with `lat` and `lon`. It also takes what [gps::last](gps::last) gives, so that no place shows the last view.
See: map::show, gps::here

```rune
pub fn start() {
    let lat = 38.89;
    let lon = -77.03;
    #{ home: #{ lat, lon } }
}

pub fn view(s) {
    let m = ui::map(s.home)
        .pin(s.home, "Home")
        .zoom(14);
    ui::page("Home", [m])
}
```

## type ui::Map
What [ui::map](ui::map) gives.

## ui::Map::pin(place: Object, text: String) -> Map
A pin on the map with a name.

```rune
let home = #{
    lat: 38.89, lon: -77.03,
};
let m = ui::map(home)
    .pin(home, "Home");
```

## ui::Map::track(places: Vec) -> Map
A line through a list of places.

```rune
let a = #{
    lat: 38.89, lon: -77.03,
};
let b = #{
    lat: 38.90, lon: -77.04,
};
let m = ui::map(a).track([a, b]);
```

## ui::Map::zoom(n: i64) -> Map
How near the map is: 6 shows a country, 11 a town, 16 streets.

```rune
let m = ui::map(#{
    lat: 38.89, lon: -77.03,
})
.zoom(11);
```

## ui::canvas(call: fn(s, c)) -> Canvas
A drawing of 240 × 264 points. Your function gets the state and the canvas, and draws on it; its functions are at [Ink](ui::Ink). It is called after each handler, so change the state and not the picture.
Words: draw, drawing, game, graphics, example

```rune
pub fn start() {
    #{ x: 20 }
}

pub fn view(s) {
    ui::page("Ball", [
        ui::canvas(draw),
    ])
    .every(50, step)
}

fn step(s) {
    s.x = (s.x + 4) % 240;
}

fn draw(s, c) {
    c.disc(s.x, 130, 8);
}
```

## type ui::Canvas
What [ui::canvas](ui::canvas) gives.

## ui::Canvas::tap(call: fn(s, x, y)) -> Canvas
Calls your function when the drawing is touched, with the point.

```rune
pub fn start() {
    #{ x: 120, y: 130 }
}

pub fn view(s) {
    ui::page("Dot", [
        ui::canvas(draw)
            .tap(touch),
    ])
}

fn touch(s, x, y) {
    s.x = x;
    s.y = y;
}

fn draw(s, c) {
    c.disc(s.x, s.y, 10);
}
```

## ui::Canvas::drag(call: fn(s, x, y)) -> Canvas
Calls your function while a finger moves over the drawing, with each new point.

```rune
pub fn start() {
    #{ points: [] }
}

pub fn view(s) {
    ui::page("Pen", [
        ui::canvas(draw).drag(add),
    ])
}

fn add(s, x, y) {
    s.points.push((x, y));
}

fn draw(s, c) {
    for (x, y) in s.points {
        c.dot(x, y);
    }
}
```

## type ui::Ink
What the function of a [canvas](ui::canvas) draws with. The left top corner is 0, 0; to the right x grows up to 239, and down y grows up to 263.
Words: draw, drawing, graphics

## ui::Ink::rect(x: i64, y: i64, w: i64, h: i64)
A filled rectangle. `x` and `y` are its left top corner, `w` and `h` its size.

```rune draw
c.rect(20, 20, 100, 60);
```

## ui::Ink::frame(x: i64, y: i64, w: i64, h: i64)
The outline of a rectangle.

```rune draw
c.frame(20, 20, 100, 60);
```

## ui::Ink::fill(x: i64, y: i64, w: i64, h: i64, fill: i64)
A rectangle filled with one of five patterns, from 0, white, to 4, black.

```rune draw
for i in 0..5 {
    c.fill(
        20 + 40 * i, 20, 40, 60, i,
    );
}
```

## ui::Ink::line(x: i64, y: i64, x2: i64, y2: i64)
A line from one point to another.

```rune draw
c.line(0, 0, 239, 263);
```

## ui::Ink::disc(x: i64, y: i64, r: i64)
A filled circle around a point; `r` is its radius.

```rune draw
c.disc(120, 132, 40);
```

## ui::Ink::ring(x: i64, y: i64, r: i64)
The outline of a circle.

```rune draw
c.ring(120, 132, 40);
```

## ui::Ink::dot(x: i64, y: i64)
A single point.

```rune draw
for x in 0..100 {
    c.dot(x * 2, 100);
}
```

## ui::Ink::text(x: i64, y: i64, what: any)
Text with its left top corner at a point.

```rune draw
c.text(20, 20, "Points: 12");
```

## ui::Ink::icon(x: i64, y: i64, name: String)
An icon from the HandOS set, 16 × 16 points. The names are at [Row::icon](ui::Row::icon).

```rune draw
c.icon(20, 20, "place");
```

## ui::Ink::white()
Draws in white from here on, to take something away or to write on black.

```rune draw
c.rect(20, 20, 200, 40);
c.white();
c.text(30, 30, "White on black");
```

## ui::Ink::black()
Draws in black again, as at the start.

```rune draw
c.white();
c.black();
c.dot(10, 10);
```

## async ui::ask(question: String, verb: String) -> bool
Asks the owner. True if they chose `verb`, false after Cancel. Name what will happen: "Delete", not "OK".
Words: dialog, question, confirm

```rune
let yes = ui::ask(
    "Delete all points?", "Delete",
).await;
if yes {
    println!("Deleted");
}
```

## async ui::input(label: String, text: String) -> Option<String>
Asks for a line of text. `text` stands there at first. Gives `Some(text)`, or `None` after Cancel; a `?` behind it ends the handler then.
Words: dialog, enter
See: option

```rune
let name = ui::input(
    "Your name", "",
).await;
match name {
    Some(name) => println!(
        "Hello {name}",
    ),
    None => println!("No name"),
}
```

## ui::toast(text: String)
Shows one line for two and a half seconds.
Words: message

```rune
ui::toast("Saved");
```

## ui::banner(text: String)
Shows a message at the top that stays until it is read, also while the app is closed.
Words: message, notification

```rune
ui::banner("Tea is ready");
```

## ui::badge(n: i64)
The number on the app's icon in the launcher. 0 takes it away.

```rune
ui::badge(3);
```
