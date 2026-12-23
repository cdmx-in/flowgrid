#![no_main]

// A Jenkins `config.xml` is whatever a compromised Jenkins sends. Whatever it is, the analysis
// must come back, and a draft it makes must read back through the strict pipeline parser.

#[allow(dead_code)]
#[path = "../../src/pipeline.rs"]
mod pipeline;

#[allow(dead_code)]
#[path = "jenkins_modules.rs"]
mod jenkins;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let analysis = jenkins::analyze::analyze("fuzz", data);
    if let Some(draft) = &analysis.draft {
        assert!(pipeline::parse(draft.as_bytes(), pipeline::DEFAULT_MAX_TIMEOUT).is_ok());
    }
});
