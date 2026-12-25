#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_settings_fuzz::settings_mount(data));
