#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_books_fuzz::books_convert(data));
