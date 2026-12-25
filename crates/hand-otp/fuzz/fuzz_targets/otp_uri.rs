#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_otp_fuzz::otp_uri(data));
