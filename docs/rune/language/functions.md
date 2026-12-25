# Functions
Words: fn, return, pub, argument, call, recursion

A function has a name, arguments in brackets, and a body. The last line without `;` is what it gives back.

```rune
fn area(w, h) {
    w * h
}

pub fn main() {
    println!("{}", area(3, 4));
}
```
```output
12
```

No types are written: a wrong kind of value is only noticed when the program runs. The number of arguments must be right.

`return` leaves at once:

```rune
fn price(age) {
    if age < 6 {
        return 0;
    }
    if age < 18 { 5 } else { 9 }
}

pub fn main() {
    println!(
        "{} {} {}",
        price(3),
        price(12),
        price(40),
    );
}
```
```output
0 5 9
```

A function without a value gives `()`, which is called *unit* and means nothing. The order of functions in the file does not matter.

`pub` is needed for what is called from outside: `start`, `view`, `wake` and `main`. To give back two values use a [tuple](tuples).

## Functions as values
The name without brackets is the function itself. That is how handlers are given to buttons.

```rune
fn double(n) {
    n * 2
}

fn twice(f, n) {
    f(f(n))
}

pub fn main() {
    println!(
        "{}", twice(double, 5),
    );
}
```
```output
20
```
See: closures, structs, errors
