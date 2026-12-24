#![no_main]

#[allow(dead_code)]
#[path = "../../src/mask.rs"]
mod mask;

use mask::{Masker, Stream};

// No form of a secret survives, however the output is cut into pieces. The input is the secret up
// to the first NUL, then a byte for the size of the pieces, then the output.
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let mut parts = data.splitn(2, |&b| b == 0);
    let (Some(secret), Some([size, output @ ..])) = (parts.next(), parts.next()) else {
        return;
    };
    let Ok(secret) = std::str::from_utf8(secret) else {
        return;
    };
    // A `*` of the secret's own could be made again by a mark.
    if secret.contains('*') || secret.len() > 256 {
        return;
    }
    let Ok(masker) = Masker::new([secret]) else {
        return;
    };
    // The secret itself in the middle of the output, so that every input tries something.
    let mut text = output.to_vec();
    text.splice(text.len() / 2..text.len() / 2, secret.bytes());

    let (mut stream, mut masked) = (Stream::default(), Vec::new());
    for piece in text.chunks(usize::from(*size).max(1)) {
        masker.push(&mut stream, piece, &mut masked);
    }
    masker.end(&mut stream, &mut masked);
    // Covering what was masked finds nothing left to cover.
    let mut again = masked.clone();
    masker.cover(&mut again);
    assert!(again == masked, "a form survived");

    let mut covered = text.clone();
    masker.cover(&mut covered);
    assert_eq!(covered.len(), text.len());
    let mut twice = covered.clone();
    masker.cover(&mut twice);
    assert!(twice == covered, "a form survived the cover");
});
