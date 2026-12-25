#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| hand_speech_fuzz::tts_lexicon(data));
