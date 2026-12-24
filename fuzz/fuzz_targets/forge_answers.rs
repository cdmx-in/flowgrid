#![no_main]

#[allow(dead_code)]
#[path = "../../src/forge/answers.rs"]
mod answers;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = answers::refs(data);
    let _ = answers::pulls(data);
    let _ = answers::commit(data);
    let _ = answers::compare(data);
    let _ = answers::app(data);
    let _ = answers::token(data);
    let _ = answers::installations(data);
    let _ = answers::repos(data);
    let _ = answers::hook_id(data);
    let _ = answers::hooks(data);
    let _ = answers::bitbucket::hooks(data);
    let _ = answers::bitbucket::refs(data);
    let _ = answers::bitbucket::pulls(data);
    let _ = answers::bitbucket::repos(data);
    let _ = answers::bitbucket::repo(data);
    let _ = answers::bitbucket::commit(data);
    let _ = answers::bitbucket::diffstat(data);
    let _ = answers::bitbucket::hook(data);
});
