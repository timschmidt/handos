# Your own types: struct
Words: struct, impl, self, method, class, type, constant

A `struct` is a type with fixed fields. `impl` gives it functions of its own; those with `self` are called on a value, with a point.

```rune
struct Account {
    name,
    cents,
}

impl Account {
    fn new(name) {
        Account { name, cents: 0 }
    }

    fn add(self, cents) {
        self.cents += cents;
    }

    fn show(self) {
        let c = self.cents as f64;
        format!(
            "{}: {:.2}",
            self.name,
            c / 100.0,
        )
    }
}

pub fn main() {
    let a = Account::new("Ada");
    a.add(1250);
    println!("{}", a.show());
}
```
```output
Ada: 12.50
```

A misspelt field is found when it is used, and a method that is not there only stops the program when it runs.

## Other forms
```rune
struct Point(x, y);
struct Empty;

pub fn main() {
    let p = Point(3, 4);
    println!("{} {}", p.0, p.1);
    let Point(x, _) = p;
    println!("{x}");
}
```
```output
3 4
3
```

N: The state of an app holds plain data only. Keep an [object](objects) in it, not a value of your own type.
See: enums, objects, functions
