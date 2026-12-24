#![no_main]

#[allow(dead_code)]
#[path = "../../src/pipeline.rs"]
mod pipeline;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = pipeline::parse(data, pipeline::DEFAULT_MAX_TIMEOUT);
    // A login is sent with the name written out, so that name must read as the same registry.
    if let Some(found) = std::str::from_utf8(data).ok().and_then(pipeline::image_ref) {
        let full = found.full();
        assert_eq!(pipeline::image_ref(&full), Some(found), "{full}");
    }
});
