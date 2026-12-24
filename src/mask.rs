//! Hides secrets in what a job prints. The runner masks before it uploads and the server masks
//! again before it stores. A courtesy, not a boundary: a job that transforms or splits a value
//! prints something this does not know.
//!
//! Self-contained (also compiled into the fuzz target).

use aho_corasick::{AhoCorasick, AhoCorasickKind};
use base64::prelude::*;
use std::collections::BTreeSet;

/// A shorter form would hide ordinary words. The server refuses a secret shorter than this.
pub const MIN: usize = 8;
const MARK: &[u8] = b"***";

/// Every form of a run's secrets. No `Debug`: the forms are the secrets.
#[derive(Default)]
pub struct Masker {
    search: Option<AhoCorasick>,
    /// Sorted, without repeats.
    forms: Vec<Vec<u8>>,
}

/// Output on its way through [`Masker::push`].
#[derive(Default)]
pub struct Stream {
    /// Read and not yet written out: it may be the start of a secret.
    held: Vec<u8>,
    /// Bytes at the front of `held` that a mark already written stands for.
    covered: usize,
}

impl Masker {
    pub fn new<'a>(
        secrets: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, aho_corasick::BuildError> {
        let mut forms = Vec::new();
        // Once each: every step that lists a secret hands it in again.
        let secrets: BTreeSet<&str> = secrets.into_iter().collect();
        for secret in secrets {
            let value = secret.as_bytes();
            add_forms(value, &mut forms);
            // A space or newline pasted with a value is lost by `echo $X` and by most clients.
            if value.trim_ascii() != value {
                add_forms(value.trim_ascii(), &mut forms);
            }
        }
        forms.retain(|form| form.len() >= MIN);
        forms.sort_unstable();
        forms.dedup();
        // Not the full DFA that `AhoCorasick::new` picks for few patterns: it takes hundreds of
        // MB for large values, and the server holds a masker for every running run.
        // ponytail: one automaton of every form. A run is given at most 128 KiB of values (see
        // `step_secrets`), which takes some 50 MB.
        let search = if forms.is_empty() {
            None
        } else {
            let mut builder = AhoCorasick::builder();
            builder.kind(Some(AhoCorasickKind::ContiguousNFA));
            Some(builder.build(&forms)?)
        };
        Ok(Self { search, forms })
    }

    /// Length of the longest form.
    pub fn longest(&self) -> usize {
        self.forms.iter().map(Vec::len).max().unwrap_or(0)
    }

    /// The stretches of `data` that are part of a form, in order, those that overlap as one.
    fn hits(&self, data: &[u8]) -> Vec<(usize, usize)> {
        let Some(search) = &self.search else {
            return Vec::new();
        };
        let mut found: Vec<(usize, usize)> = search
            .find_overlapping_iter(data)
            .map(|m| (m.start(), m.end()))
            .collect();
        found.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (from, to) in found {
            match merged.last_mut() {
                Some(last) if from < last.1 => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        merged
    }

    /// Overwrites every hit with `*` of the same length: offsets into the data still hold.
    pub fn cover(&self, data: &mut [u8]) {
        for (from, to) in self.hits(data) {
            data[from..to].fill(b'*');
        }
    }

    /// The same text with `***` for each hit.
    pub fn text(&self, text: &str) -> String {
        let (mut stream, mut out) = (Stream::default(), Vec::new());
        self.push(&mut stream, text.as_bytes(), &mut out);
        self.end(&mut stream, &mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Adds `data` and appends to `out` what is settled. What could still be the start of a
    /// form stays in `stream` until more arrives, or until [`Masker::end`].
    pub fn push(&self, stream: &mut Stream, data: &[u8], out: &mut Vec<u8>) {
        stream.held.extend_from_slice(data);
        let cut = stream.held.len() - self.partial(&stream.held);
        self.write(stream, cut, out);
    }

    /// No more is coming.
    pub fn end(&self, stream: &mut Stream, out: &mut Vec<u8>) {
        let cut = stream.held.len();
        self.write(stream, cut, out);
    }

    /// Length of the longest tail of `data` that a form starts with and goes beyond.
    fn partial(&self, data: &[u8]) -> usize {
        let first = data.len().saturating_sub(self.longest().saturating_sub(1));
        (first..data.len())
            .find(|&at| {
                let tail = &data[at..];
                let from = self.forms.partition_point(|form| form.as_slice() < tail);
                self.forms[from..]
                    .iter()
                    .take_while(|form| form.starts_with(tail))
                    .any(|form| form.len() > tail.len())
            })
            .map_or(0, |at| data.len() - at)
    }

    /// Writes out the first `cut` bytes held. A hit that starts before `cut` is whole, because
    /// no form can start before it and still be incomplete.
    fn write(&self, stream: &mut Stream, cut: usize, out: &mut Vec<u8>) {
        // Up to here the bytes are written, or a mark stands for them.
        let mut done = stream.covered;
        for (from, to) in self.hits(&stream.held) {
            if from >= cut {
                break;
            }
            if from >= done {
                out.extend_from_slice(&stream.held[done..from]);
                out.extend_from_slice(MARK);
            }
            done = done.max(to);
        }
        if done < cut {
            out.extend_from_slice(&stream.held[done..cut]);
        }
        stream.covered = done.saturating_sub(cut);
        stream.held.drain(..cut);
    }
}

/// The ways a value is commonly printed.
fn add_forms(value: &[u8], out: &mut Vec<Vec<u8>>) {
    out.push(value.to_vec());
    quoted(value, out);
    for upper in [false, true] {
        // By most, as a form field, by `encodeURIComponent`, by Python's `quote`.
        for (also, plus) in [("", false), ("", true), ("!*'()", false), ("/", false)] {
            out.push(url(value, also.as_bytes(), plus, upper));
        }
    }
    // Base64 of text around the value: the value can begin at any of three places in a group of
    // three bytes. The characters that also depend on a neighbour are cut off.
    for before in 0..3 {
        let mut data = vec![0; before];
        data.extend_from_slice(value);
        let first = (before * 8).div_ceil(6);
        let end = data.len() * 8 / 6;
        for engine in [&BASE64_STANDARD_NO_PAD, &BASE64_URL_SAFE_NO_PAD] {
            let text = engine.encode(&data);
            if first < end {
                out.push(text.as_bytes()[first..end].to_vec());
            }
        }
    }
    // The value alone, encoded to its end.
    for engine in [
        &BASE64_STANDARD,
        &BASE64_STANDARD_NO_PAD,
        &BASE64_URL_SAFE,
        &BASE64_URL_SAFE_NO_PAD,
    ] {
        out.push(engine.encode(value).into_bytes());
    }
    if value.contains(&b'\n') {
        for line in value.split(|&b| b == b'\n') {
            let line = line.trim_ascii();
            out.push(line.to_vec());
            quoted(line, out);
        }
    }
}

/// As a shell or a serialiser quotes it.
fn quoted(value: &[u8], out: &mut Vec<Vec<u8>>) {
    let replaced = |pairs: &[(u8, &[u8])]| -> Vec<u8> {
        value
            .iter()
            .flat_map(|byte| {
                pairs
                    .iter()
                    .find(|(from, _)| from == byte)
                    .map_or_else(|| vec![*byte], |(_, to)| to.to_vec())
            })
            .collect()
    };
    out.push(replaced(&[(b'\'', br"'\''")]));
    out.push(replaced(&[(b'\'', br#"'"'"'"#)]));
    out.push(replaced(&[(b'\\', br"\\"), (b'"', br#"\""#)]));
    out.push(replaced(&[(b'\\', br"\\"), (b'\'', br"\'")]));
    out.push(replaced(&[
        (b'\\', br"\\"),
        (b'"', br#"\""#),
        (b'\'', br"\'"),
    ]));
}

/// Percent encoded. `also`: bytes left as they are beside the unreserved ones.
fn url(value: &[u8], also: &[u8], plus: bool, upper: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in value {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) || also.contains(&byte) {
            out.push(byte);
        } else if byte == b' ' && plus {
            out.push(b'+');
        } else {
            let hex = match upper {
                true => format!("%{byte:02X}"),
                false => format!("%{byte:02x}"),
            };
            out.extend_from_slice(hex.as_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "s3cr3t va\\lue'\"&=?>~";

    fn masker(secrets: &[&str]) -> Masker {
        Masker::new(secrets.iter().copied()).unwrap()
    }

    /// The pieces through a stream, one after the other.
    fn run(masker: &Masker, pieces: &[&[u8]]) -> String {
        let (mut stream, mut out) = (Stream::default(), Vec::new());
        for piece in pieces {
            masker.push(&mut stream, piece, &mut out);
        }
        masker.end(&mut stream, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn every_form_is_masked_at_every_split() {
        let masker = masker(&[SECRET]);
        let mut forms = vec![
            SECRET.to_owned(),
            "s3cr3t%20va%5Clue%27%22%26%3D%3F%3E~".to_owned(),
            "s3cr3t+va%5clue%27%22%26%3d%3f%3e~".to_owned(),
            r#"s3cr3t va\lue'\''"&=?>~"#.to_owned(),
            r#"s3cr3t va\lue'"'"'"&=?>~"#.to_owned(),
            r#"s3cr3t va\\lue'\"&=?>~"#.to_owned(),
            r#"s3cr3t va\\lue\'"&=?>~"#.to_owned(),
            BASE64_STANDARD.encode(SECRET),
            BASE64_URL_SAFE_NO_PAD.encode(SECRET),
        ];
        forms.sort();
        for form in &forms {
            let text = format!("before {form} after\n");
            let bytes = text.as_bytes();
            let want = "before *** after\n";
            assert_eq!(run(&masker, &[bytes]), want, "{form}");
            for i in 0..=bytes.len() {
                assert_eq!(
                    run(&masker, &[&bytes[..i], &bytes[i..]]),
                    want,
                    "{form} {i}"
                );
            }
            let single: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(run(&masker, &single), want, "{form} byte by byte");
            // The server's way keeps every offset.
            let mut covered = bytes.to_vec();
            masker.cover(&mut covered);
            let stars = "*".repeat(form.len());
            assert_eq!(covered, format!("before {stars} after\n").into_bytes());
        }
    }

    #[test]
    fn base64_at_each_alignment() {
        let value = "correct-horse-battery";
        let masker = masker(&[value]);
        for before in ["", "a", "ab", "abc", "user:", "x-access-token:"] {
            for after in ["", "1", "12", "123"] {
                let text = format!("{before}{value}{after}");
                for engine in [&BASE64_STANDARD, &BASE64_URL_SAFE] {
                    let encoded = engine.encode(&text);
                    let masked = masker.text(&encoded);
                    // What is left is the neighbours and at most the edge characters.
                    assert!(masked.contains("***"), "{before}|{after}: {masked}");
                    let kept = masked.len() - MARK.len();
                    let neighbours = (before.len() + after.len()) * 4 / 3 + 6;
                    assert!(kept <= neighbours, "{before}|{after}: {masked}");
                }
            }
        }
    }

    #[test]
    fn a_multi_line_value_is_masked_line_by_line() {
        let key = "-----BEGIN KEY-----\r\nMIIEvQIBADANBg\nkqhkiG9w0BAQEFAASC\nab\n";
        let masker = masker(&[key]);
        assert_eq!(
            masker.text("> MIIEvQIBADANBg <\n> kqhkiG9w0BAQEFAASC <\nab\n"),
            // A line too short to be a form of its own is left.
            "> *** <\n> *** <\nab\n"
        );
    }

    #[test]
    fn the_longest_match_wins() {
        let masker = masker(&["password", "password-and-more", "more-of-it-all"]);
        assert_eq!(masker.text("password-and-more!"), "***!");
        assert_eq!(masker.text("password-and-mor!"), "***-and-mor!");
        // Two that overlap are one mark, and none of either is left.
        assert_eq!(masker.text("password-and-more-of-it-all."), "***.");
        for i in 0..28 {
            let text = b"password-and-more-of-it-all.";
            assert_eq!(run(&masker, &[&text[..i], &text[i..]]), "***.", "{i}");
        }
        assert_eq!(masker.text("passwordpassword"), "******");
    }

    #[test]
    fn a_space_or_newline_pasted_with_a_value_does_not_unmask_it() {
        let bare = "hunter2-hunter2";
        for pasted in [" ", "\n", "\r\n"].map(|end| format!("\t{bare}{end}")) {
            let masker = masker(&[&pasted]);
            assert_eq!(masker.text(&format!("key={bare}.")), "key=***.");
            for sent in [bare.to_owned(), format!("user:{bare}")] {
                let sent = BASE64_STANDARD.encode(sent);
                assert!(masker.text(&sent).contains("***"), "{pasted:?} {sent}");
            }
        }
        let masker = masker(&["first-line-of-it  \n  second-line-of-it\t\n"]);
        assert_eq!(
            masker.text("first-line-of-it;second-line-of-it;"),
            "***;***;"
        );
    }

    #[test]
    fn url_encoded_as_javascript_and_python_do_it() {
        let masker = masker(&["pa ss/(word)!*'"]);
        for seen in [
            "pa%20ss%2F(word)!*'",
            "pa%20ss/%28word%29%21%2A%27",
            "pa%20ss/%28word%29%21%2a%27",
        ] {
            assert_eq!(masker.text(seen), "***", "{seen}");
        }
    }

    #[test]
    fn large_values_do_not_take_hundreds_of_megabytes() {
        // Eight values of 16 KiB, the most a run is given, of every printable character, so
        // that each encoding differs.
        let values: Vec<String> = (0..8_u32)
            .map(|v| {
                (0..16 * 1024_u32)
                    .map(|i| char::from(b' ' + ((i * 7 + v * 13) % 95) as u8))
                    .collect()
            })
            .collect();
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let used = masker(&values).search.unwrap().memory_usage();
        assert!(used < 100 << 20, "{used} bytes");
    }

    #[test]
    fn output_that_only_looks_like_a_start_is_not_held_for_ever() {
        let masker = masker(&["abababab-secret"]);
        let (mut stream, mut out) = (Stream::default(), Vec::new());
        for _ in 0..1000 {
            masker.push(&mut stream, b"ab", &mut out);
            assert!(stream.held.len() < masker.longest());
        }
        masker.push(&mut stream, b"\n", &mut out);
        assert!(stream.held.is_empty());
        assert_eq!(out.len(), 2001);
        // Nothing to hide: nothing is held.
        let (mut stream, mut out) = (Stream::default(), Vec::new());
        Masker::default().push(&mut stream, b"abc", &mut out);
        assert_eq!(out, b"abc");
        // A form under 8 bytes is dropped: an ordinary short word is never hidden.
        assert_eq!(super::tests::masker(&["short"]).text("short"), "short");
    }
}
