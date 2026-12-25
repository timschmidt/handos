#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_tags_fuzz::lyrics(data));
