// Read-only BitTorrent v1 verification for a destination that already exists.
use crate::picker::Plan;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[derive(Deserialize)]
struct Torrent {
    info: Info,
}
#[derive(Deserialize)]
struct Info {
    #[serde(rename = "piece length")]
    length: u64,
    pieces: serde_bytes::ByteBuf,
}

fn conflict() -> io::Error {
    io::Error::other("Destination exists but could not be verified. Choose a different folder.")
}

pub fn root(plan: &Plan) -> io::Result<&str> {
    let mut first = None;
    for (name, _) in &plan.files {
        if !Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(conflict());
        }
        let top = name
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(conflict)?;
        if first.is_some_and(|v| v != top) {
            return Err(conflict());
        }
        first = Some(top);
    }
    first.ok_or_else(conflict)
}

pub fn existing(plan: &Plan, dest: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(dest.join(root(plan)?)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn regular(base: &Path, name: &str, size: u64, exact: bool) -> io::Result<fs::File> {
    let mut path = base.to_owned();
    for part in Path::new(name).components() {
        path.push(part);
        if path.symlink_metadata()?.is_symlink() {
            return Err(conflict());
        }
    }
    let meta = path.metadata()?;
    if !meta.is_file() || meta.len() > size || (exact && meta.len() != size) {
        return Err(conflict());
    }
    fs::File::open(path)
}

pub struct Report {
    pub valid: u64,
    pub total: u64,
}

pub fn inspect(mut plan: Plan, base: PathBuf) -> io::Result<Report> {
    if plan.files.is_empty() {
        plan.files = crate::picker::list_local(&plan.metadata)?;
    }
    scan(plan, base, false)
}

pub fn check(plan: Plan, base: PathBuf) -> io::Result<u64> {
    scan(plan, base, true).map(|r| r.total)
}

// Preflight rejects the first conflict. A manual check counts good pieces
// across the entire selection, including pieces shared with skipped files.
fn scan(plan: Plan, base: PathBuf, preflight: bool) -> io::Result<Report> {
    root(&plan)?;
    let torrent: Torrent =
        serde_bencode::from_bytes(&fs::read(&plan.metadata)?).map_err(|_| conflict())?;
    let Info { length, pieces } = torrent.info;
    let total = plan
        .files
        .iter()
        .try_fold(0_u64, |acc, (_, size)| acc.checked_add(*size))
        .ok_or_else(conflict)?;
    if length == 0
        || !pieces.len().is_multiple_of(20)
        || total.div_ceil(length) != (pieces.len() / 20) as u64
    {
        return Err(conflict());
    }
    let mut hashes = pieces.chunks(20);
    let mut used = 0;
    let mut digest = Sha1::new();
    let mut buffer = [0u8; 65536];
    let mut report = Report { valid: 0, total: 0 };
    let mut selected = 0;
    let mut missing = false;
    let mut remaining = total;
    for (i, (name, len)) in plan.files.iter().enumerate() {
        let wanted = plan.skipped.binary_search(&(i + 1)).is_err();
        let mapped;
        let path = if !preflight && !wanted {
            let key = plan
                .metadata
                .file_stem()
                .and_then(|k| k.to_str())
                .ok_or_else(conflict)?;
            mapped = format!(".tide-pieces-{key}/{}", i + 1);
            &mapped
        } else {
            name
        };
        let mut file = match regular(&base, path, *len, preflight) {
            Ok(f) => Some(f),
            Err(e) if !preflight && e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return Err(conflict()),
        };
        let mut left = *len;
        if wanted {
            report.total += len;
        }
        while left > 0 {
            let count = left.min(length - used).min(buffer.len() as u64);
            let chunk = &mut buffer[..count as usize];
            if let Some(f) = &mut file {
                match f.read_exact(chunk) {
                    Ok(()) => digest.update(chunk),
                    Err(e) if !preflight && e.kind() == io::ErrorKind::UnexpectedEof => {
                        file = None;
                        missing = true;
                    }
                    Err(e) => return Err(e),
                }
            } else {
                missing = true;
            }
            if wanted {
                selected += count;
            }
            remaining -= count;
            used += count;
            left -= count;
            if used == length || remaining == 0 {
                let matches = hashes.next() == Some(&digest.finalize_reset()[..]);
                if matches && !missing {
                    report.valid += selected;
                } else if preflight {
                    return Err(conflict());
                }
                used = 0;
                selected = 0;
                missing = false;
            }
        }
    }
    Ok(report)
}

#[test]
fn files_are_checked_across_boundaries_without_writes() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("dest");
    fs::create_dir_all(base.join("bundle")).unwrap();
    let metadata = root.path().join("test.torrent");
    let mut bytes = b"d4:infod12:piece lengthi3e6:pieces40:".to_vec();
    bytes.extend(Sha1::digest(b"abc"));
    bytes.extend(Sha1::digest(b"de"));
    bytes.extend(b"ee");
    fs::write(&metadata, bytes).unwrap();
    let plan = Plan {
        metadata,
        indices: "1-2".into(),
        skipped: vec![],
        files: vec![("bundle/one".into(), 2), ("bundle/two".into(), 3)],
    };
    fs::write(base.join("bundle/one"), b"ab").unwrap();
    let file = base.join("bundle/two");
    fs::write(&file, b"cde").unwrap();
    assert_eq!(check(plan.clone(), base.clone()).unwrap(), 5);
    fs::write(&file, b"xyz").unwrap();
    assert!(check(plan.clone(), base.clone()).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"xyz");
    fs::write(&file, b"c").unwrap();
    assert!(check(plan, base).is_err());
}

#[test]
fn inspect_counts_only_verified_selected_bytes_across_partial_files() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("bundle")).unwrap();
    fs::create_dir(dir.join(".tide-pieces-key")).unwrap();
    let metadata = dir.join("key.torrent");
    let mut torrent = b"d4:infod12:piece lengthi3e6:pieces60:".to_vec();
    for piece in [b"abc", b"def", b"ghi"] {
        torrent.extend(Sha1::digest(piece));
    }
    torrent.extend(b"ee");
    fs::write(&metadata, torrent).unwrap();
    let plan = Plan {
        metadata,
        indices: "2".into(),
        skipped: vec![1],
        files: vec![("bundle/one".into(), 2), ("bundle/two".into(), 7)],
    };
    fs::write(dir.join("bundle/two"), b"cdef").unwrap();
    let audit = || inspect(plan.clone(), dir.to_owned()).unwrap();
    assert_eq!(audit().total, 7);
    assert_eq!(audit().valid, 3);
    fs::write(dir.join(".tide-pieces-key/1"), b"ab").unwrap();
    assert_eq!(audit().valid, 4);
    fs::write(dir.join("bundle/two"), b"cxyzghi").unwrap();
    assert_eq!(audit().valid, 4);
    fs::write(dir.join("bundle/two"), b"cdefghi").unwrap();
    assert_eq!(audit().valid, 7);
    assert!(!dir.join("bundle/one").exists());
}
