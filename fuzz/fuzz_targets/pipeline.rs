#![no_main]

#[allow(dead_code)]
#[path = "../../src/pipeline.rs"]
mod pipeline;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = pipeline::parse(data, pipeline::DEFAULT_MAX_TIMEOUT);
});
