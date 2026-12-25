#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_player_fuzz::player_resume(data));
