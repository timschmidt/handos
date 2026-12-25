# One of several: enum
Words: enum, variant, choice

An `enum` is a type with a fixed set of cases. A case can carry values. `match` tells them apart.

```rune
enum Shape {
    Dot,
    Circle(r),
    Box { w, h },
}

fn area(shape) {
    match shape {
        Shape::Dot => 0,
        Shape::Circle(r) =>
            3 * r * r,
        Shape::Box { w, h } =>
            w * h,
    }
}

pub fn main() {
    println!(
        "{}", area(Shape::Dot),
    );
    println!(
        "{}",
        area(Shape::Circle(2)),
    );
    let b = Shape::Box {
        w: 3, h: 5,
    };
    println!("{}", area(b));
}
```
```output
0
12
15
```

`Option` and `Result` are enums that come with the language. In the state of an app keep a text or a number for the case, because the state holds plain data only.
See: match, option, structs
