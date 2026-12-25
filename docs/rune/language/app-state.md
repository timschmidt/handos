# When the state changes
Words: version, upgrade, migration, saved

The first version of your app saved `#{ n: 3 }`. The new one also wants `s.step`. `start()` is not called again, because a state is there, so the key is missing and `s.step` stops the app.

Fill in what is missing at the top of `view`:

```rune
pub fn start() {
    #{ n: 0, step: 1 }
}

pub fn view(s) {
    if !s.contains_key("step") {
        s.step = 1;
    }
    ui::page("Counter", [
        ui::text(s.n).big(),
    ])
        .button("Count", count)
}

fn count(s) {
    s.n += s.step;
}
```

While you still try things out it is quicker to clear the app's data, so that `start()` runs again.
See: app, objects
