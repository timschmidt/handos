#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_image_fuzz::decode(data));
