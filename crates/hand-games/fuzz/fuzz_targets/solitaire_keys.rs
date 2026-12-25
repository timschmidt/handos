#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_games_fuzz::solitaire_keys(data));
