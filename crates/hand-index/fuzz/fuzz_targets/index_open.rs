#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_index_fuzz::index_open(data));
