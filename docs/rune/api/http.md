# http
Data from the web, over Wi-Fi and only over https.
Words: web, internet, download, json, network

The owner is asked once for each host. All three functions give an `Err` with a sentence when there is no network, no answer, or no permission.

## async http::get(url: String) -> Result<Object>
Fetches an address. Gives an object with `status`, which is 200 if all is well, and `text`.
Asks: http
Gives: #{ status: 200, text: "hello" }

```rune
let r = http::get(
    "https://example.org/tree",
).await?;
println!(
    "{}: {}", r.status, r.text,
);
Ok(())
```

## async http::post(url: String, body: String) -> Result<Object>
Sends a text to an address and gives the answer, like [http::get](http::get).
Asks: http
Gives: #{ status: 200, text: "" }

```rune
let r = http::post(
    "https://example.org/log",
    "steps=4000",
).await?;
println!("{}", r.status);
Ok(())
```

## async http::json(url: String) -> Result<any>
Fetches data in the form JSON and gives it as lists and objects.
Asks: http
Gives: #{ name: "Ash", height: 12.5 }

```rune
let tree = http::json(
    "https://example.org/tree",
).await?;
println!("{}", tree.name);
Ok(())
```
