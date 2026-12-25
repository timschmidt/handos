# std
Our words for Rune's functions that are used most. They replace the text in `std.txt`; its examples stay unless there is one here.

## text std
What comes with Rune itself, apart from the functions of HandOS. The common names, like `Vec`, `Option` and `println!`, can be used without `std`.

## text std::iter
Going through values one by one. See [Iterators](iterators).

## text std::iter::Iterator
The functions of every iterator: what `list.iter()`, `text.chars()` or a range gives. See [Iterators](iterators).
Words: iterator, iter

## text std::iter::DoubleEndedIterator
The functions of iterators that can also start from the end, like those of lists.

## text std::iter::ExactSizeIterator
The functions of iterators that know how many values are left.

## text std::iter::Iterator::next
Gives the next value as `Some(value)`, or `None` at the end.

## text std::iter::Iterator::nth
Gives the value after leaving out `n` others: `nth(0)` is the next one. `None` if there are not so many.

## text std::iter::Iterator::count
Counts the values. The iterator is used up.

## text std::iter::Iterator::fold
Puts all values together. `f(so_far, value)` is called for each one and gives the new `so_far`, which starts as `init`.

## text std::iter::Iterator::reduce
Like [fold](std::iter::Iterator::fold), but starts with the first value. `None` if there are no values.

## text std::iter::Iterator::find
Gives the first value for which the function gives `true`, or `None`.

## text std::iter::Iterator::any
Whether the function gives `true` for at least one value.

## text std::iter::Iterator::all
Whether the function gives `true` for every value. Also `true` if there are no values.

## text std::iter::Iterator::chain
Goes on with a second iterator after the end of the first.

## text std::iter::Iterator::enumerate
Numbers the values: gives pairs `(0, first)`, `(1, second)` and so on.

## text std::iter::Iterator::filter
Keeps only the values for which the function gives `true`.

## text std::iter::Iterator::map
Changes each value: gives what the function makes of it.

## text std::iter::Iterator::filter_map
Changes and chooses at once. The function gives `Some(new)` for what is kept and `None` for what is left out.

## text std::iter::Iterator::flat_map
The function gives a list for each value; all of these lists come out as one row of values.

## text std::iter::Iterator::peekable
Makes an iterator that can look at the next value without taking it: see [peek](std::iter::Peekable::peek).

## text std::iter::Iterator::skip
Leaves out the first `n` values.

## text std::iter::Iterator::take
Gives the first `n` values only.

## text std::iter::Iterator::sum
Adds all values. The kind of number must be named: `sum::<i64>()` or `sum::<f64>()`.

```rune
println!(
    "{}",
    [1, 2, 3].iter().sum::<i64>(),
);
println!(
    "{}",
    [0.5, 1.0].iter().sum::<f64>(),
);
```
```output
6
1.5
```

## text std::iter::Iterator::product
Multiplies all values. The kind of number must be named: `product::<i64>()` or `product::<f64>()`.

## text std::iter::Iterator::collect
Puts all values into a new list, object or text. What it shall be must be named: `collect::<Vec>()`, `collect::<Tuple>()`, `collect::<Object>()` from pairs of key and value, or `collect::<String>()` from characters or texts.

```rune
let names = ["b", "a"].iter()
    .map(|n| n.to_uppercase());
println!(
    "{:?}", names.collect::<Vec>(),
);
println!(
    "{}",
    ['o', 'k'].iter()
        .collect::<String>(),
);
let ages = [("ada", 36)].iter()
    .collect::<Object>();
println!("{}", ages.ada);
```
```output
["B", "A"]
ok
36
```

## text std::iter::DoubleEndedIterator::rev
Turns the order around: the last value comes first.

## text std::iter::empty
Makes an iterator without values.

## text std::iter::once
Makes an iterator with a single value.

## text std::panic
Stops the handler with a message. For what must never happen; for all else give an `Err`. See [Errors](errors).

## text std::is_readable
Whether a value can be read. It cannot after it was moved into a function that keeps it.

## text std::is_writable
Whether a value can be changed.

## text std::stringify
Gives the text of the code between the brackets, without running it.

## text std::char
A single character, like `'a'`. See [Text](text).

## text std::char::from_i64
Gives the character with a number in Unicode, as an [Option](option). Not every number has one.

## text std::char::to_digit
The value of a digit as an [Option](option). `radix` is 10 for ordinary numbers, 16 for hexadecimal ones.

## text std::string::String
Text. How to use it: [Text](text).
Words: text, str

## text std::string::String::from
Makes a new text from another one.

## text std::string::String::new
Makes an empty text.

## text std::string::String::len
The length in bytes. Letters like `é` have more than one: use `text.chars().count()` to count letters.

## text std::string::String::contains
Whether a part is found in the text.

## text std::string::String::starts_with
Whether the text begins with a part.

## text std::string::String::ends_with
Whether the text ends with a part.

## text std::string::String::push
Adds one character at the end.

## text std::string::String::push_str
Adds a text at the end. `text += "more"` does the same.

## text std::string::String::clear
Makes the text empty.

## text std::string::String::is_empty
Whether the text has no letters at all.

## text std::string::String::char_at
The character that begins at a byte, as an [Option](option). `None` past the end or inside of a letter like `é`.

```rune
let s = "né";
assert_eq!(s.char_at(1), Some('é'));
// Inside of the é.
assert_eq!(s.char_at(2), None);
```

## text std::string::String::split
Takes a text apart at each place where `value` stands. Gives an [iterator](iterators); `collect::<Vec>()` makes a list of it. `value` is a text, a character, or a function that says which characters to split at.

## text std::string::String::split_once
Takes a text apart at the first place where `value` stands. Gives `Some((before, after))`, or `None` if it is not found.

## text std::string::String::split_str
Takes a text apart at each place where another text stands, like [split](std::string::String::split).

## text std::string::String::trim
Gives the text without spaces and new lines at both ends.

## text std::string::String::trim_end
Gives the text without spaces and new lines at the end.

## text std::string::String::replace
Gives a text in which each `from` is changed to `to`.

## text std::string::String::chars
Gives the characters one by one.

## text std::string::String::get
Gives a part of the text by the numbers of its bytes, like `text.get(0..3)`, as an [Option](option). `None` if it ends inside of a letter.

```rune
let s = "a tree";
assert_eq!(s.get(2..4), Some("tr"));
assert_eq!(s.get(2..), Some("tree"));
assert_eq!(s.get(2..99), None);
```

## text std::string::String::parse
Reads a value from a text. What it shall be must be named: `parse::<i64>()`, `parse::<f64>()` or `parse::<char>()`. Gives a [Result](errors), because the text may be something else.

```rune
println!(
    "{:?}", "42".parse::<i64>(),
);
println!(
    "{:?}", "4.5".parse::<f64>(),
);
println!(
    "{}",
    "four".parse::<i64>().is_err(),
);
```
```output
Ok(42)
Ok(4.5)
true
```

## text std::string::String::to_lowercase
Gives the text in small letters.

## text std::string::String::to_uppercase
Gives the text in capital letters.

```rune
let s = "tree";
assert_eq!(s.to_uppercase(), "TREE");
```

## text std::bytes::Bytes
A row of bytes, numbers from 0 to 255, for data that is not text.

## text std::cmp
Comparing values and putting them in order.

## text std::cmp::min
Gives the smaller one of two values.

## text std::cmp::max
Gives the larger one of two values.

## text std::cmp::Ord
The functions of values that have an order: whole numbers, texts, characters.

## text std::cmp::Ord::cmp
Compares two values. Gives `Ordering::Less`, `Ordering::Equal` or `Ordering::Greater`, as [sort_by](std::vec::Vec::sort_by) wants it.

```rune
use std::cmp::Ordering;

assert_eq!(
    1.cmp(2), Ordering::Less,
);
assert_eq!(
    "b".cmp("a"),
    Ordering::Greater,
);
```

## text std::cmp::Ord::min
Gives the smaller one of two values.

## text std::cmp::Ord::max
Gives the larger one of two values.

## text std::cmp::Ordering
The result of a comparison: what comes first.

## text std::clone
Making a second value like the first.

## text std::clone::Clone
The function of values that can be copied. See [Variables](variables).
Words: copy

## text std::clone::Clone::clone
Makes a second value like this one. Without it, two names stand for the same list or object. Only the outer list or object is new; see [Variables](variables).
Words: copy

## text std::clone::clone
Makes a second value like the first, like [value.clone()](std::clone::Clone::clone).

## text std::f64
Decimal numbers. How to use them: [Numbers](numbers).
Words: decimal, float

## text std::i64
Whole numbers. How to use them: [Numbers](numbers).
Words: integer

## text std::u64
Whole numbers that are never negative. Bytes are of this kind; everything else is `i64`. See [Numbers](numbers).

## text std::f64::round
Gives the nearest whole number, still as a decimal: write `x.round() as i64` for an `i64`. A half goes away from 0.

## text std::f64::floor
Rounds down to a whole number, still as a decimal.

## text std::f64::ceil
Rounds up to a whole number, still as a decimal.

## text std::f64::abs
Gives the number without its sign.

## text std::i64::abs
Gives the number without its sign.

## text std::f64::clamp
Gives the number, but not less than `min` and not more than `max`.

## text std::f64::to
Changes the kind of the number: `x.to::<i64>()`. The same as `x as i64`.

## text std::i64::to
Changes the kind of the number: `n.to::<f64>()`. The same as `n as f64`.

## text std::i64::pow
Multiplies the number with itself, `pow` times in all: `2.pow(10)` is 1024.

## text std::i64::parse
Reads a whole number from a text. Gives a [Result](errors). `text.parse::<i64>()` does the same.

## text std::f64::consts
Numbers like pi.
Words: pi, math

## text std::future
Waiting for something. See [Waiting](async).

## text std::future::Future
What an `async` function gives: a value that comes later. Get it with `.await`. See [Waiting](async).

## text std::future::join
Waits for several things at once, and gives all results together: a list for a list, a tuple for a tuple. See [Waiting](async).

## text std::fmt
Putting values into texts. See [Formats](format).

## text std::fmt::format
Puts values into a text, and gives the text. All about it: [Formats](format).

## text std::io
Printing to Output.

## text std::io::println
Prints a line to Output. Values are put in as with [format!](std::fmt::format): see [Formats](format).
Words: print, output

```rune
let n = 3;
println!("{n} apples");
println!("{} {:.1}", "pi", 3.14);
```
```output
3 apples
pi 3.1
```

## text std::io::print
Prints to Output, without a new line at the end. See [Formats](format).
Words: output

## text std::io::dbg
Prints any value as a program would write it. For finding mistakes; see [Frequent mistakes](mistakes).
Words: debug

## text std::object::Object
Values under names, made with `#{ }`. How to use it: [Objects](objects).
Words: object, record

```rune
let tree = #{
    name: "Ash", height: 25,
};
println!(
    "{} {}",
    tree.name,
    tree["height"],
);
```
```output
Ash 25
```

## text std::object::Object::new
Makes an empty object. `#{}` does the same.

## text std::object::Object::len
How many keys there are.

## text std::object::Object::is_empty
Whether there are no keys.

## text std::object::Object::insert
Puts a value under a key. Gives the old value as `Some`, or `None`. `object[key] = value` does the same.

## text std::object::Object::remove
Takes a key away. Gives its value as `Some`, or `None` if it was not there.

## text std::object::Object::clear
Takes all keys away.

## text std::object::Object::contains_key
Whether there is a value under a key.

## text std::object::Object::get
Gives the value under a key as an [Option](option): `None` if the key is not there.

## text std::object::Object::iter
Gives pairs of key and value one by one. The order is not fixed.

## text std::object::Object::keys
Gives the keys one by one. The order is not fixed.

## text std::object::Object::values
Gives the values one by one. The order is not fixed.

## text std::ops
Ranges, and the operators as functions.

## text std::ops::cmp
Compares two values, for [sort_by](std::vec::Vec::sort_by). `a.cmp(b)` does the same.

## text std::ops::Range
Numbers from `a` to before `b`, written `a..b`. See [Loops](loops).
Words: range

## text std::ops::RangeInclusive
Numbers from `a` to `b`, with `b`, written `a..=b`. See [Loops](loops).

## text std::ops::RangeFrom
Numbers from `a` on without an end, written `a..`.

## text std::ops::Function
A function as a value: a closure, or a name without brackets. See [Functions](functions).

## text std::option
What may be missing. See [Option](option).

## text std::option::Option
Something or nothing: `Some(value)` or `None`. How to use it: [Option](option).

## text std::option::Option::is_some
Whether there is a value.

## text std::option::Option::is_none
Whether there is no value.

## text std::option::Option::map
Changes the value inside of `Some` with a function. `None` stays `None`.

## text std::option::Option::and_then
Goes on with the value inside of `Some`. The function gives an `Option` itself. `None` stays `None`.

## text std::option::Option::take
Takes the value out and leaves `None` in its place.

## text std::option::Option::unwrap
Gives the value, and stops the handler if there is none. Only for what cannot happen: see [Option](option).

## text std::option::Option::expect
Gives the value, and stops the handler with your message if there is none.

## text std::option::Option::unwrap_or
Gives the value, or `default` if there is none.

## text std::option::Option::unwrap_or_else
Gives the value, or calls a function to make one if there is none.

## text std::option::Option::ok_or
Makes a [Result](errors) of it: `Ok(value)`, or `Err(err)` if there is none.

## text std::option::Option::ok_or_else
Makes a [Result](errors) of it: `Ok(value)`, or an `Err` with what the function gives.

## text std::option::Option::transpose
Turns `Some(Ok(x))` into `Ok(Some(x))`, `Some(Err(e))` into `Err(e)`, and `None` into `Ok(None)`.

## text std::result
What can go wrong. See [Errors](errors).

## text std::result::Result
Either `Ok(value)` or `Err(reason)`. How to use it: [Errors](errors).

## text std::result::Result::is_ok
Whether it is an `Ok`.

## text std::result::Result::is_err
Whether it is an `Err`.

## text std::result::Result::ok
Makes an [Option](option) of it. The reason of an `Err` is lost.

## text std::result::Result::unwrap
Gives the value of `Ok`, and stops the handler at an `Err`. Often `?` is better: see [Errors](errors).

## text std::result::Result::expect
Gives the value of `Ok`, and stops the handler with your message at an `Err`.

## text std::result::Result::unwrap_or
Gives the value of `Ok`, or `default` for an `Err`.

## text std::result::Result::unwrap_or_else
Gives the value of `Ok`. For an `Err` it calls a function with the reason to make one.

## text std::result::Result::map
Changes the value inside of `Ok` with a function. An `Err` stays as it is.

## text std::result::Result::and_then
Goes on with the value inside of `Ok`. The function gives a `Result` itself. An `Err` stays as it is.

## text std::test
Checks that stop the program if something is not as it must be.

## text std::test::assert
Stops with an error if the condition is not true. A message can follow it.
Words: check

## text std::test::assert_eq
Stops with an error if two values are not the same.
Words: check

## text std::test::assert_ne
Stops with an error if two values are the same.
Words: check

## text std::tuple
A few values together. See [Tuples](tuples).

## text std::tuple::Tuple
A few values together, like `(1, "a")`. How to use it: [Tuples](tuples).

## text std::vec
Lists. See [Lists](vectors).

## text std::vec::Vec
A list of values in order. How to use it: [Lists](vectors).
Words: list, array

```rune
let trees = ["Ash", "Birch"];
trees.push("Cedar");
println!("{} {}", trees[0], trees.len());
```
```output
Ash 3
```

## text std::vec::Vec::new
Makes an empty list. `[]` does the same.

## text std::vec::Vec::len
How many values are in the list.

## text std::vec::Vec::is_empty
Whether the list has no values.

## text std::vec::Vec::get
Gives the value at a place as an [Option](option): `None` if the list is not so long. The first place is 0. With a range, like `list.get(0..2)`, it gives a part of the list.

## text std::vec::Vec::clear
Takes all values away.

## text std::vec::Vec::extend
Adds all values of another list at the end.

## text std::vec::Vec::iter
Gives the values one by one, for `map`, `filter` and the other functions of [iterators](iterators).

## text std::vec::Vec::pop
Takes the last value away and gives it as `Some`, or `None` if the list is empty.

## text std::vec::Vec::push
Adds a value at the end.
Words: append, add

## text std::vec::Vec::remove
Takes the value at a place away and gives it. The ones behind it move up. Stops the handler if there is no such place.
Words: delete

## text std::vec::Vec::insert
Puts a value in at a place. The ones from there on move back. Stops the handler if the list is shorter than that.

## text std::vec::Vec::sort
Puts the values in order, the smallest first. All must be of the same kind. Decimals cannot be sorted in this way if one of them is not a number (NaN).
Words: order

## text std::vec::Vec::sort_by
Puts the values in your own order. The function gets two values and says which comes first, mostly with `a.cmp(b)`, or `b.cmp(a)` for the largest first.
Words: order

```rune
let list = [3, 1, 2];
list.sort_by(|a, b| b.cmp(a));
println!("{list:?}");
```
```output
[3, 2, 1]
```

## text std::vec::Vec::resize
Makes the list `new_len` long: cuts it off, or fills it up with `value`.

## text std::any
Asking for the type of a value. Mostly `is` is enough: see [What kind of value is it?](types).

## text std::bool
True or false. See [If and else](if).
Words: boolean, true, false

## text std::vec::Vec::with_capacity
Makes an empty list with room for some values. This only saves time with very long lists.

## text std::cmp::PartialEq
The functions behind `==` and `!=`.

## text std::cmp::PartialEq::eq
Whether two values are the same, like `a == b`.

## text std::cmp::PartialEq::ne
Whether two values are not the same, like `a != b`.

## text std::cmp::Eq
Values that are always the same as themselves. Decimals are not, because of `NAN`.

## text std::cmp::PartialOrd
The functions behind `<`, `<=`, `>` and `>=`.

## text std::cmp::PartialOrd::lt
Whether the value is less than another one, like `a < b`.

## text std::cmp::PartialOrd::le
Whether the value is less than another one or the same, like `a <= b`.

## text std::cmp::PartialOrd::gt
Whether the value is more than another one, like `a > b`.

## text std::cmp::PartialOrd::ge
Whether the value is more than another one or the same, like `a >= b`.

## text std::cmp::PartialOrd::partial_cmp
Compares two values. Gives an [Option](option), because decimals like `NAN` have no order.

## text std::iter::Peekable
An iterator that can look at the next value without taking it. Made by [peekable](std::iter::Iterator::peekable).

## text std::iter::Peekable::peek
Looks at the next value without taking it. `None` at the end.

## text std::ops::RangeFull
Everything, written `..`: `list.get(..)` gives the whole list.

## text std::ops::RangeTo
Everything before `b`, written `..b`.

## text std::ops::RangeToInclusive
Everything up to `b`, with `b`, written `..=b`.

## text std::ops::Range::contains
Whether a value lies in the range.

## text std::ops::RangeInclusive::contains
Whether a value lies in the range.

## text std::any::Type
The type of a value as a value of its own.

## text std::any::type_name_of_val
Gives the name of a value's type as a text.

## text std::string
Text. See [Text](text).

## text std::object
Values under names. See [Objects](objects).

## text std::num
Reading numbers from texts.

## text std::bytes
Data that is not text.

## text std::u64::parse
Reads a whole number that is not negative from a text. Gives a [Result](errors).

## text std::char::is_alphabetic
Whether the character is a letter, of any script.

```rune
assert!('a'.is_alphabetic());
assert!('é'.is_alphabetic());
assert!(!'1'.is_alphabetic());
```

## text std::char::is_numeric
Whether the character is a digit or another sign for a number, like `½`. For the digits 0 to 9 alone use [to_digit](std::char::to_digit).

```rune
assert!('7'.is_numeric());
assert!('½'.is_numeric());
assert!(!'a'.is_numeric());
```
