//! Reading a `.tar.gz` of kept files, which is hostile input: a build chose every byte in it.
//! One walk with the checks, for the runner that is about to upload an archive, for the server
//! that receives it (from a runner it does not trust), and for whatever unpacks one.

use anyhow::{bail, ensure};
use flate2::read::MultiGzDecoder;
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::ops::Bound;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use tar::Header;

/// What an archive may hold.
#[derive(Clone, Copy)]
pub struct Limits {
    /// Bytes of the files together, unpacked.
    pub bytes: u64,
    /// Files and directories.
    pub entries: u64,
}

/// Reads the whole archive and refuses it at the first entry that is not a plain file or a
/// directory below it, that another `tar` might read differently, or past a limit. What it
/// accepts, [`unpack`] can write. Returns the number of files.
pub fn check(archive: impl Read, limits: Limits) -> anyhow::Result<u64> {
    walk(archive, None, limits)
}

/// The same, writing what it reads into `dir`. The directory must be empty and nothing else may
/// write to it meanwhile. No link is ever made in it, so no entry can be written through one.
/// After an error `dir` holds part of the archive: throw it away.
// For deploys, which are not built.
#[cfg_attr(not(test), allow(dead_code))]
pub fn unpack(archive: impl Read, dir: &Path, limits: Limits) -> anyhow::Result<u64> {
    ensure!(
        std::fs::read_dir(dir)?.next().is_none(),
        "{} is not empty",
        dir.display()
    );
    walk(archive, Some(dir), limits)
}

/// The longest name, or link target, an entry may have.
const NAME_MAX: u64 = 4096;
/// The most directories deep an entry may be.
const DEPTH_MAX: usize = 128;
/// The most bytes of headers, long names and padding one entry can take in the stream.
const PER_ENTRY: u64 = 12 * 1024;

/// A header every `tar` reads the same way: GNU's, as the runner's `tar` writes it, with a
/// name, nothing where the other format keeps the start of one, numbers in plain octal and a
/// type: without one, some read a directory off the name even when a long name replaces it. A
/// reader that reads a header otherwise, or gives up on it, goes on to find headers in the data.
// ponytail: this also refuses a file of 8 GiB or more, whose size is written in base 256. Allow
// that form if a limit that large is ever wanted.
fn plain(header: &Header) -> bool {
    let raw = header.as_bytes();
    header.as_gnu().is_some()
        && raw[0] != 0
        && raw[156] != 0
        && raw[124..135].iter().all(|b| (b'0'..=b'7').contains(b))
        && raw[135] == 0
        && raw[148..156]
            .iter()
            .all(|b| matches!(b, b'0'..=b'7' | b' ' | 0))
        && raw[345..].iter().all(|&b| b == 0)
}

/// The path of an entry, when it stays below the archive: no `..`, not absolute.
fn below(path: &Path) -> anyhow::Result<PathBuf> {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => clean.push(name),
            Component::CurDir => {}
            _ => bail!("{}: a path that leaves the archive", path.display()),
        }
    }
    Ok(clean)
}

fn walk(archive: impl Read, into: Option<&Path>, limits: Limits) -> anyhow::Result<u64> {
    // What the files and their headers can take. Past this the stream just ends, so that a
    // small archive cannot make the reader inflate without end, and it is refused below.
    let room = limits
        .bytes
        .saturating_add(limits.entries.saturating_mul(PER_ENTRY))
        .saturating_add(64 * 1024);
    // Every gzip member, as `tar` reads them: nothing in a second one goes unseen.
    let mut archive = tar::Archive::new(MultiGzDecoder::new(archive).take(room));
    let (mut entries, mut bytes) = (0u64, 0u64);
    let mut files: HashMap<PathBuf, u64> = HashMap::new();
    // Every entry's path, in path order: what is below one comes right after it.
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    // Raw, and long names are read here: the library's own reading of them holds a name of any
    // length in memory. It also means no pax header rewrites what the next entry is.
    let (mut long_name, mut long_link) = (None, None);
    for entry in archive.entries()?.raw(true) {
        let mut entry = entry?;
        ensure!(
            plain(entry.header()),
            "an entry that not every tar reads the same way"
        );
        let kind = entry.header().entry_type();
        if kind.is_gnu_longname() || kind.is_gnu_longlink() {
            ensure!(entry.size() <= NAME_MAX, "a name longer than a path can be");
            let mut name = Vec::new();
            entry.read_to_end(&mut name)?;
            name.truncate(name.iter().position(|&b| b == 0).unwrap_or(name.len()));
            let slot = if kind.is_gnu_longname() {
                &mut long_name
            } else {
                &mut long_link
            };
            let name = PathBuf::from(std::ffi::OsString::from_vec(name));
            ensure!(slot.replace(name).is_none(), "two long names for one entry");
            continue;
        }
        entries += 1;
        ensure!(
            entries <= limits.entries,
            "more than {} entries",
            limits.entries
        );
        let named = match long_name.take() {
            Some(name) => name,
            None => entry.path()?.into_owned(),
        };
        let link = match long_link.take() {
            Some(link) => Some(link),
            None => entry.link_name()?.map(|l| l.into_owned()),
        };
        // `tar` takes a name that ends in `/` for a directory, whatever the type says.
        ensure!(
            kind.is_dir() || !named.as_os_str().as_bytes().ends_with(b"/"),
            "{}: a file named as a directory",
            named.display()
        );
        let path = below(&named)?;
        ensure!(
            path.components().count() <= DEPTH_MAX,
            "{}: more than {DEPTH_MAX} directories deep",
            path.display()
        );
        ensure!(
            !path.ancestors().skip(1).any(|a| files.contains_key(a)),
            "{}: below a file",
            path.display()
        );
        if kind.is_dir() {
            // Its data would be read as the next headers.
            ensure!(entry.size() == 0, "a directory with data");
            ensure!(
                !files.contains_key(&path),
                "{}: a file and a directory",
                path.display()
            );
            if let Some(dir) = into {
                std::fs::create_dir_all(dir.join(&path))?;
            }
            seen.insert(path);
            continue;
        }
        ensure!(!path.as_os_str().is_empty(), "an entry without a name");
        let from = (Bound::Included(path.as_path()), Bound::Unbounded);
        ensure!(
            !seen
                .range::<Path, _>(from)
                .next()
                .is_some_and(|next| next.starts_with(&path)),
            "{}: there already, or a directory",
            path.display()
        );
        // tar writes the second name of one file as a link to the first. Only to a file that
        // came before it, and it is unpacked as a copy.
        let same_as = if kind.is_hard_link() {
            ensure!(entry.size() == 0, "a link with data");
            let target = below(&link.unwrap_or_default())?;
            ensure!(
                files.contains_key(&target),
                "{}: a link to a file that is not in the archive",
                path.display()
            );
            Some(target)
        } else {
            ensure!(
                kind.is_file(),
                "{}: a symbolic link, device or other special entry",
                path.display()
            );
            None
        };
        let size = match &same_as {
            Some(target) => files[target],
            None => entry.size(),
        };
        bytes = bytes.saturating_add(size);
        ensure!(
            bytes <= limits.bytes,
            "the files are larger than {} bytes",
            limits.bytes
        );
        if let Some(dir) = into {
            let to = dir.join(&path);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // The permissions, without setuid, setgid, sticky, and writing by others: a build
            // runs with `umask 000`.
            let mode = entry.header().mode().unwrap_or(0o644) & 0o755;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode | 0o600)
                .open(&to)?;
            match &same_as {
                Some(target) => {
                    std::io::copy(&mut std::fs::File::open(dir.join(target))?, &mut file)?
                }
                None => std::io::copy(&mut entry, &mut file)?,
            };
        }
        seen.insert(path.clone());
        files.insert(path, size);
    }
    ensure!(
        long_name.is_none() && long_link.is_none(),
        "a long name without its entry"
    );
    // Nothing may follow the end but the zeros that pad it, since another `tar` might read on.
    // And the stream must end by itself, not because the room ran out.
    let mut rest = archive.into_inner();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = rest.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ensure!(
            buf[..n].iter().all(|&b| b == 0),
            "data after the end of the archive"
        );
    }
    ensure!(
        rest.limit() > 0,
        "the archive unpacks to more than {room} bytes"
    );
    Ok(files.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::os::unix::fs::PermissionsExt;
    use tar::{Builder, EntryType, Header};

    const ROOMY: Limits = Limits {
        bytes: 1024,
        entries: 8,
    };

    /// An archive of `(kind, name, link target, content)`, with the names written as they are:
    /// the builder would refuse the hostile ones.
    fn archive(entries: &[(EntryType, &str, &str, &[u8])]) -> anyhow::Result<Vec<u8>> {
        let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (kind, name, link, content) in entries {
            let mut header = Header::new_gnu();
            header.set_entry_type(*kind);
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.as_old_mut().linkname[..link.len()].copy_from_slice(link.as_bytes());
            header.set_size(content.len() as u64);
            header.set_mode(0o4777);
            header.set_cksum();
            builder.append(&header, *content)?;
        }
        Ok(builder.into_inner()?.finish()?)
    }

    fn scratch(name: &str) -> anyhow::Result<PathBuf> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/test-data/{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn a_good_archive_is_unpacked_below_the_directory() -> anyhow::Result<()> {
        let good = archive(&[
            (EntryType::Directory, "./bin/", "", b""),
            (EntryType::Regular, "./bin/app", "", b"#!/bin/sh\n"),
            (EntryType::Link, "./bin/again", "./bin/app", b""),
            (EntryType::Regular, "notes/a b.txt", "", b"hi"),
        ])?;
        assert_eq!(check(&good[..], ROOMY)?, 3);
        let dir = scratch("unpack")?;
        assert_eq!(unpack(&good[..], &dir, ROOMY)?, 3);
        assert_eq!(std::fs::read(dir.join("bin/again"))?, b"#!/bin/sh\n");
        assert_eq!(std::fs::read(dir.join("notes/a b.txt"))?, b"hi");
        // Executable as it was, never setuid or writable by others.
        let mode = std::fs::metadata(dir.join("bin/app"))?.permissions().mode();
        assert_eq!(mode & 0o7133, 0o111, "{mode:o}");
        // A directory with something in it is not one to unpack into.
        assert!(unpack(&good[..], &dir, ROOMY).is_err());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn anything_that_could_leave_the_directory_is_refused() -> anyhow::Result<()> {
        use EntryType::{Char, Fifo, Link, Regular, Symlink};
        for (kind, name, link) in [
            (Regular, "../out", ""),
            (Regular, "a/../../out", ""),
            (Regular, "/etc/out", ""),
            (Symlink, "a", "/etc"),
            (Symlink, "a", "b"),
            (Link, "a", "/etc/passwd"),
            (Link, "a", "../out"),
            (Link, "a", "never-seen"),
            (Char, "null", ""),
            (Fifo, "pipe", ""),
        ] {
            let bad = archive(&[(kind, name, link, b"")])?;
            assert!(check(&bad[..], ROOMY).is_err(), "{kind:?} {name} {link}");
        }
        // In a second gzip member, after one whose tar has no end: `tar` would read on.
        let mut first = GzEncoder::new(Vec::new(), Compression::fast());
        let mut plain = Header::new_gnu();
        plain.set_path("fine")?;
        plain.set_size(0);
        plain.set_cksum();
        std::io::Write::write_all(&mut first, plain.as_bytes())?;
        let mut two = first.finish()?;
        two.extend(archive(&[(Regular, "../out", "", b"")])?);
        assert!(check(&two[..], ROOMY).is_err());
        let dir = scratch("hostile")?;
        let bad = archive(&[(Symlink, "a", "/tmp", b""), (Regular, "a/x", "", b"x")])?;
        assert!(unpack(&bad[..], &dir, ROOMY).is_err());
        assert!(std::fs::symlink_metadata(dir.join("a")).is_err());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn the_limits_hold() -> anyhow::Result<()> {
        let one = |n: usize| archive(&[(EntryType::Regular, "a", "", &vec![0; n])]);
        assert!(check(&one(1024)?[..], ROOMY).is_ok());
        assert!(check(&one(1025)?[..], ROOMY).is_err());
        // Zeros pack to almost nothing and are still counted as they unpack.
        assert!(check(&one(1 << 20)?[..], ROOMY).is_err());
        let many: Vec<String> = (0..9).map(|i| format!("f{i}")).collect();
        let many: Vec<_> = many
            .iter()
            .map(|n| (EntryType::Regular, n.as_str(), "", &b""[..]))
            .collect();
        assert!(check(&archive(&many[..8])?[..], ROOMY).is_ok());
        assert!(check(&archive(&many)?[..], ROOMY).is_err());
        // A second name of a file counts as the file it copies.
        let linked = archive(&[
            (EntryType::Regular, "a", "", &[0; 600]),
            (EntryType::Link, "b", "a", b""),
        ])?;
        assert!(check(&linked[..], ROOMY).is_err());
        // Cut short, or not an archive at all.
        let whole = one(1024)?;
        assert!(check(&whole[..whole.len() / 2], ROOMY).is_err());
        assert!(check(&b"not a gzip"[..], ROOMY).is_err());
        Ok(())
    }

    /// `.tar.gz` of these uncompressed bytes.
    fn gz(plain: &[u8]) -> anyhow::Result<Vec<u8>> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        std::io::Write::write_all(&mut encoder, plain)?;
        Ok(encoder.finish()?)
    }

    /// One header of one file, changed before its checksum, with its data.
    fn block(mut header: Header, change: impl FnOnce(&mut Header), data: &[u8]) -> Vec<u8> {
        header.as_old_mut().name[0] = b'a';
        header.set_entry_type(EntryType::Regular);
        header.set_size(data.len() as u64);
        change(&mut header);
        header.set_cksum();
        let mut block = header.as_bytes().to_vec();
        block.extend(data);
        block.resize(block.len().next_multiple_of(512), 0);
        block
    }

    #[test]
    fn what_another_tar_would_read_differently_is_refused() -> anyhow::Result<()> {
        use EntryType::{Directory, Link, Regular};
        let gnu = Header::new_gnu;
        // A header hidden in data that some readers do not skip.
        let hidden = block(gnu(), |h| h.set_entry_type(EntryType::Symlink), b"");
        for bad in [
            archive(&[(Directory, "d/", "", &hidden)])?,
            archive(&[(Regular, "a", "", b""), (Link, "b", "a", &hidden)])?,
            // A regular file that is a directory to `tar`, so that its data is headers.
            archive(&[(Regular, "d/", "", &hidden)])?,
        ] {
            assert!(check(&bad[..], ROOMY).is_err());
        }
        let good = gz(&block(gnu(), |_| {}, b"x"))?;
        assert_eq!(check(&good[..], ROOMY)?, 1);
        type Change = fn(&mut Header);
        let changes: [(Header, Change); 5] = [
            (Header::new_ustar(), |_| {}),
            (Header::new_old(), |_| {}),
            // Where ustar keeps the start of a long name, which some read in any header.
            (gnu(), |h| h.as_mut_bytes()[345] = b'.'),
            // A size in base 256, which readers cut off at different widths.
            (gnu(), |h| {
                h.as_old_mut().size = [0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
            }),
            // No name: the end of the archive to some, which then read the data as headers.
            (gnu(), |h| h.as_old_mut().name = [0; 100]),
        ];
        for (i, (header, change)) in changes.into_iter().enumerate() {
            let bad = gz(&block(header, change, b"x"))?;
            assert!(check(&bad[..], ROOMY).is_err(), "change {i}");
        }
        // No type, and a name ending in `/` that a long name replaces: Python reads a
        // directory, does not skip the data, and finds the headers in it.
        let long = |h: &mut Header| h.set_entry_type(EntryType::GNULongName);
        let mut untyped = block(gnu(), long, b"safe\0");
        let as_v7 = |h: &mut Header| {
            h.as_old_mut().name[..2].copy_from_slice(b"x/");
            h.as_mut_bytes()[156] = 0;
        };
        untyped.extend(block(gnu(), as_v7, &hidden));
        assert!(check(&gz(&untyped)?[..], ROOMY).is_err());
        // Something after the end, which a reader that goes past a zero block would find.
        let mut after = block(gnu(), |_| {}, b"x");
        after.extend([0; 512]);
        after.extend(block(gnu(), |_| {}, b"y"));
        assert!(check(&gz(&after)?[..], ROOMY).is_err());
        Ok(())
    }

    #[test]
    fn a_stream_that_runs_out_of_room_is_refused() -> anyhow::Result<()> {
        // Zeros after the end pass, up to the room; past it the rest would go unread.
        let mut padded = block(Header::new_gnu(), |_| {}, b"x");
        padded.resize(padded.len() + 10 * 1024, 0);
        assert!(check(&gz(&padded)?[..], ROOMY).is_ok());
        padded.resize(1 << 20, 0);
        assert!(check(&gz(&padded)?[..], ROOMY).is_err());
        Ok(())
    }

    #[test]
    fn what_could_not_be_unpacked_is_refused() -> anyhow::Result<()> {
        use EntryType::{Directory, Regular};
        for bad in [
            vec![(Regular, "a", ""), (Regular, "a", "")],
            vec![(Regular, "a", ""), (Regular, "./a", "")],
            vec![(Regular, "a", ""), (Regular, "a/b", "")],
            vec![(Regular, "a/b", ""), (Regular, "a", "")],
            vec![(Regular, "a", ""), (Directory, "a/", "")],
            vec![(Directory, "a/", ""), (Regular, "a", "")],
        ] {
            let entries: Vec<_> = bad.iter().map(|(k, n, l)| (*k, *n, *l, &b""[..])).collect();
            assert!(check(&archive(&entries)?[..], ROOMY).is_err(), "{bad:?}");
        }
        // A directory again is nothing new, and `a-b` is not below `a`.
        let fine = archive(&[
            (Directory, "a/", "", b""),
            (Regular, "a/b", "", b""),
            (Directory, "a/", "", b""),
            (Regular, "a-b", "", b""),
        ])?;
        assert_eq!(check(&fine[..], ROOMY)?, 2);
        Ok(())
    }

    #[test]
    fn a_long_name_is_read_and_a_huge_one_refused() -> anyhow::Result<()> {
        let named = |name: &str| -> anyhow::Result<Vec<u8>> {
            let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
            let mut header = Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
            header.set_entry_type(EntryType::Regular);
            // Longer than the header's 100 bytes: written as a GNU long name before it.
            builder.append_data(&mut header, name, &b"x"[..])?;
            Ok(builder.into_inner()?.finish()?)
        };
        let long = format!("{}/file", "d".repeat(150));
        let dir = scratch("long")?;
        assert_eq!(unpack(&named(&long)?[..], &dir, ROOMY)?, 1);
        assert_eq!(std::fs::read(dir.join(&long))?, b"x");
        std::fs::remove_dir_all(dir)?;
        let room = Limits {
            bytes: 1 << 20,
            entries: 8,
        };
        assert!(check(&named(&"a".repeat(5000))?[..], room).is_err());
        let deep = |n: usize| named(&format!("{}f", "d/".repeat(n)));
        assert!(check(&deep(127)?[..], room).is_ok());
        assert!(check(&deep(128)?[..], room).is_err());
        // Long names are not entries of their own: eight files are within a limit of eight.
        let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for i in 0..8 {
            let mut header = Header::new_gnu();
            header.set_entry_type(EntryType::Regular);
            header.set_size(0);
            header.set_mode(0o644);
            builder.append_data(&mut header, format!("{long}{i}"), &b""[..])?;
        }
        let eight = builder.into_inner()?.finish()?;
        assert_eq!(check(&eight[..], ROOMY)?, 8);
        // One long name for an entry, not two.
        let name = |h: &mut Header| h.set_entry_type(EntryType::GNULongName);
        let mut two = block(Header::new_gnu(), name, b"one\0");
        two.extend(block(Header::new_gnu(), name, b"two\0"));
        two.extend(block(Header::new_gnu(), |_| {}, b""));
        assert!(check(&gz(&two)?[..], ROOMY).is_err());
        // A pax header could rename or resize what follows: nothing here writes one.
        let pax = archive(&[(EntryType::XHeader, "x", "", b"11 path=a\n")])?;
        assert!(check(&pax[..], ROOMY).is_err());
        Ok(())
    }
}
