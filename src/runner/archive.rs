//! Reading a `.tar.gz` of kept files, which is hostile input: a build chose every byte in it.
//! One walk with the checks, for the runner that is about to upload an archive, for the server
//! that receives it (from a runner it does not trust), and for whatever unpacks one.

use anyhow::{bail, ensure};
use flate2::read::MultiGzDecoder;
use std::collections::HashMap;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

/// What an archive may hold.
#[derive(Clone, Copy)]
pub struct Limits {
    /// Bytes of the files together, unpacked.
    pub bytes: u64,
    /// Files and directories.
    pub entries: u64,
}

/// Reads the whole archive and refuses it at the first entry that is not a plain file or a
/// directory below it, or past a limit. Returns the number of files.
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
    // Headers, padding and long names on top of the files. Past this the stream just ends, so
    // that a small archive cannot make the reader inflate or hold without end.
    let room = limits
        .bytes
        .saturating_add(limits.entries.saturating_mul(4096))
        .saturating_add(64 * 1024);
    // Every gzip member, as `tar` reads them: nothing in a second one goes unseen.
    let mut archive = tar::Archive::new(MultiGzDecoder::new(archive).take(room));
    let (mut entries, mut bytes) = (0u64, 0u64);
    let mut files: HashMap<PathBuf, u64> = HashMap::new();
    // Raw, and long names are read here: the library's own reading of them holds a name of any
    // length in memory. It also means no pax header rewrites what the next entry is.
    let (mut long_name, mut long_link) = (None, None);
    for entry in archive.entries()?.raw(true) {
        let mut entry = entry?;
        entries += 1;
        ensure!(
            entries <= limits.entries,
            "more than {} entries",
            limits.entries
        );
        let kind = entry.header().entry_type();
        if kind.is_gnu_longname() || kind.is_gnu_longlink() {
            ensure!(entry.size() <= NAME_MAX, "a name longer than a path can be");
            let mut name = Vec::new();
            entry.read_to_end(&mut name)?;
            name.truncate(name.iter().position(|&b| b == 0).unwrap_or(name.len()));
            let name = Some(PathBuf::from(std::ffi::OsString::from_vec(name)));
            if kind.is_gnu_longname() {
                long_name = name;
            } else {
                long_link = name;
            }
            continue;
        }
        let named = match long_name.take() {
            Some(name) => name,
            None => entry.path()?.into_owned(),
        };
        let link = match long_link.take() {
            Some(link) => Some(link),
            None => entry.link_name()?.map(|l| l.into_owned()),
        };
        let path = below(&named)?;
        if kind.is_dir() {
            if let Some(dir) = into {
                std::fs::create_dir_all(dir.join(&path))?;
            }
            continue;
        }
        ensure!(!path.as_os_str().is_empty(), "an entry without a name");
        // tar writes the second name of one file as a link to the first. Only to a file that
        // came before it, and it is unpacked as a copy.
        let same_as = if kind.is_hard_link() {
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
        files.insert(path, size);
    }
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

    #[test]
    fn a_long_name_is_read_and_a_huge_one_refused() -> anyhow::Result<()> {
        let named = |name: &str| -> anyhow::Result<Vec<u8>> {
            let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
            let mut header = Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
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
        // A pax header could rename or resize what follows: nothing here writes one.
        let pax = archive(&[(EntryType::XHeader, "x", "", b"11 path=a\n")])?;
        assert!(check(&pax[..], ROOMY).is_err());
        Ok(())
    }
}
