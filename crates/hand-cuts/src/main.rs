//! `hand-cuts [COUNT] [NAME...]`: see the library.
fn main() {
    let mut count = 10_000;
    let mut names = Vec::new();
    for a in std::env::args().skip(1) {
        match a.parse() {
            Ok(n) => count = n,
            Err(_) => names.push(a),
        }
    }
    for e in hand_cuts::ALL {
        if names.is_empty() || names.iter().any(|n| e.name == n) {
            let start = std::time::Instant::now();
            let c = (e.run)(e.name, 1, count);
            println!("{:20} {c:?} {:?}", e.name, start.elapsed());
        }
    }
}
