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

fn regular(base: &Path, name: &str, size: u64) -> io::Result<fs::File> {
    let mut path = base.to_owned();
    for part in Path::new(name).components() {
        path.push(part);
        if path.symlink_metadata()?.is_symlink() {
            return Err(conflict());
        }
    }
    let meta = path.metadata()?;
    if !meta.is_file() || meta.len() != size {
        return Err(conflict());
    }
    fs::File::open(path)
}

pub fn check(plan: Plan, base: PathBuf) -> io::Result<u64> {
    root(&plan)?;
    let torrent: Torrent =
        serde_bencode::from_bytes(&fs::read(&plan.metadata)?).map_err(|_| conflict())?;
    let Info { length, pieces } = torrent.info;
    if length == 0 {
        return Err(conflict());
    }
    let mut hashes = pieces.chunks(20);
    let mut used = 0;
    let mut digest = Sha1::new();
    let mut buffer = [0u8; 65536];
    let mut selected = 0;
    for (i, (name, len)) in plan.files.iter().enumerate() {
        let mut file = regular(&base, name, *len).map_err(|_| conflict())?;
        let mut left = *len;
        if plan.skipped.binary_search(&(i + 1)).is_err() {
            selected += len
        }
        while left > 0 {
            let count = left.min(length - used).min(buffer.len() as u64);
            file.read_exact(&mut buffer[..count as usize])?;
            digest.update(&buffer[..count as usize]);
            used += count;
            left -= count;
            if used == length {
                if hashes.next() != Some(&digest.finalize_reset()[..]) {
                    return Err(conflict());
                }
                used = 0;
            }
        }
    }
    if used != 0 && hashes.next() != Some(&digest.finalize()[..]) {
        return Err(conflict());
    }
    if hashes.next().is_some() {
        return Err(conflict());
    }
    Ok(selected)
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
