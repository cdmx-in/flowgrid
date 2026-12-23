#![no_main]

// A Jenkinsfile's text, read as data, and the secret scanner over any text.

#[allow(dead_code)]
#[path = "../../src/pipeline.rs"]
mod pipeline;

#[allow(dead_code)]
#[path = "jenkins_modules.rs"]
mod jenkins;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let _ = jenkins::declarative::read(text);
    for hit in jenkins::scan::scan(text) {
        assert!(hit.preview.chars().count() <= 4);
    }
});
