#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_audio_fuzz::targets::decode_any(data));
