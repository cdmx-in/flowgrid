#![no_main]

#[allow(dead_code)]
#[path = "../../src/oidc/token.rs"]
mod token;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = token::parse(text);
    }
});
