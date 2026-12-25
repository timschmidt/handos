//! The functions of decimal numbers that Rune leaves out without `std`.

use hand_rune::Setup;
use hand_rune::pc::run;
use hand_rune::sample::Hand;

/// Against the same functions of the PC.
#[test]
fn decimal_numbers() {
    run(Setup::default(), Hand::default(), |s| {
        for x in [-2.5_f64, -0.3, 0.0, 0.7, 2.0, 123.456] {
            let y = 1.7;
            let all: [(&str, f64); 24] = [
                ("abs()", x.abs()),
                ("acos()", x.acos()),
                ("asin()", x.asin()),
                ("atan()", x.atan()),
                ("cbrt()", x.cbrt()),
                ("ceil()", x.ceil()),
                ("cos()", x.cos()),
                ("exp()", x.exp()),
                ("exp2()", x.exp2()),
                ("floor()", x.floor()),
                ("ln()", x.ln()),
                ("log10()", x.log10()),
                ("log2()", x.log2()),
                ("round()", x.round()),
                ("sin()", x.sin()),
                ("sqrt()", x.sqrt()),
                ("tan()", x.tan()),
                ("atan2(1.7)", x.atan2(y)),
                ("div_euclid(-1.7)", x.div_euclid(-y)),
                ("log(1.7)", x.log(y)),
                ("powf(1.7)", x.powf(y)),
                ("rem_euclid(-1.7)", x.rem_euclid(-y)),
                ("powi(3)", x.powi(3)),
                ("clamp(-1.0, 1.0)", x.clamp(-1.0, 1.0)),
            ];
            let mut source = String::from("pub fn main() {\n");
            let mut want = String::new();
            for (call, value) in all {
                source += &format!("println!(\"{{:.6}}\", ({x:?}).{call});\n");
                want += &format!("{value:.6}\n");
            }
            source += "}";
            s.hand.printed.clear();
            s.start(&source).unwrap();
            assert!(s.until(|s| s.is_over()));
            assert_eq!(s.hand.problems, []);
            assert_eq!(s.hand.printed, want);
        }
    });
}
