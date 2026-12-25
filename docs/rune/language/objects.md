# Objects
Words: object, key, field, record, dictionary, map, json, hashmap

An object holds values under names. It starts with `#{`. The state of an app is one.

```rune main
let tree = #{
    name: "Ash", height: 25,
};
tree.height += 1;
tree.place = "garden";
println!(
    "{} {}",
    tree.name,
    tree.height,
);
println!("{}", tree.len());
```
```output
Ash 26
3
```

`#{ name }` is short for `#{ name: name }`. Keys with spaces, or in a variable, go in brackets:

```rune main
let ages = #{ "Ada L": 36 };
let who = "Ada L";
println!("{}", ages[who]);
ages["Bob"] = 7;
println!(
    "{}", ages.contains_key("Bob"),
);
```
```output
36
true
```

A key that is not there stops the program. `get` asks first:

```rune main
let ages = #{ ada: 36 };
match ages.get("bob") {
    Some(age) => println!("{age}"),
    None => println!(
        "Who is Bob?",
    ),
}
```
```output
Who is Bob?
```

## All keys
The order is not fixed. Sort the keys if it matters.

```rune main
let ages = #{ bob: 7, ada: 36 };
let names = ages.keys()
    .collect::<Vec>();
names.sort();
for name in names {
    println!(
        "{name}: {}", ages[name],
    );
}
```
```output
ada: 36
bob: 7
```

Keys are always texts: make one of a number with `format!("{}", n)`. For things with functions of their own make a [struct](structs).
See: std::object::Object, app, match
