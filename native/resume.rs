//! Disposable, one-session proofs. aria2 owns the actual piece maps.
use crate::rpc::Daemon;
use serde_json::json;
use sha1::{Digest, Sha1};
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Default)]
pub struct Cache {
    path: Option<PathBuf>,
    keys: HashSet<String>,
    pending: Option<File>,
}

impl Cache {
    // Called under the queue lock. Consume the file before starting any transfer,
    // so a crash or a forced kill cannot leave a trusted session behind.
    pub fn open(path: PathBuf, recovered: bool) -> Self {
        let pending = File::open(&path)
            .ok()
            .filter(|_| fs::remove_file(&path).is_ok() && !recovered);
        Self {
            path: Some(path),
            pending,
            keys: HashSet::new(),
        }
    }

    // Flush the unlink before trusting any keys. Keep this sync and the
    // JSON read off the UI thread, especially on rotating drives.
    pub fn load(&mut self) {
        if let Some(file) = self.pending.take()
            && let Some(parent) = self.path.as_deref().and_then(Path::parent)
            && File::open(parent).and_then(|f| f.sync_all()).is_ok()
        {
            self.keys = serde_json::from_reader(io::BufReader::new(file)).unwrap_or_default();
        }
    }

    pub fn save(&self, keys: Vec<String>) -> io::Result<()> {
        let Some(path) = self.path.as_ref().filter(|_| !keys.is_empty()) else {
            return Ok(());
        };
        let parent = path.parent().unwrap();
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut tmp, &keys)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        File::open(parent)?.sync_all()
    }
}

// Rebuild the manifest from aria2, including Download all jobs whose JSON
// has no file list and the private paths used for unselected boundary pieces.
pub struct Watch {
    identity: Sha1,
    files: Vec<PathBuf>,
    control: PathBuf,
    before: Option<Sha1>,
    staged: bool,
}

fn stamp(hash: &mut Sha1, path: &Path) -> Option<()> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    for value in [
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
        meta.ctime() as u64,
        meta.ctime_nsec() as u64,
    ] {
        hash.update(value.to_le_bytes());
    }
    Some(())
}

impl Watch {
    pub fn new(d: &Daemon, gid: &str, dir: &Path, torrent: &[u8], staged: bool) -> Option<Self> {
        let list = d.call("getFiles", vec![json!(gid)]).ok()?;
        let mut identity = Sha1::new();
        identity.update(b"tide-resume-v1");
        identity.update(Sha1::digest(torrent));
        let mut files = Vec::new();
        let mut control = None;
        for file in list.as_array()? {
            let path = PathBuf::from(file["path"].as_str()?);
            let name = path.strip_prefix(dir).ok()?;
            if !name.components().all(|c| matches!(c, Component::Normal(_))) {
                return None;
            }
            let selected = file["selected"].as_str()?;
            if selected == "true" && control.is_none() {
                let mut root = name.components().next()?.as_os_str().to_owned();
                root.push(".aria2");
                control = Some(dir.join(root));
            }
            identity.update(path.as_os_str().as_encoded_bytes());
            identity.update([0]);
            identity.update(selected.as_bytes());
            files.push(path);
        }
        let mut watch = Self {
            identity,
            files,
            control: control?,
            before: None,
            staged,
        };
        watch.before = watch.payload();
        Some(watch)
    }

    fn payload(&self) -> Option<Sha1> {
        let mut hash = self.identity.clone();
        for path in &self.files {
            stamp(&mut hash, path)?;
        }
        Some(hash)
    }

    fn key(&self, mut hash: Sha1) -> Option<String> {
        stamp(&mut hash, &self.control)?;
        Some(format!("{:x}", hash.finalize()))
    }

    pub fn consume(&self, cache: &mut Cache) -> bool {
        self.before
            .clone()
            .and_then(|h| self.key(h))
            .is_some_and(|k| cache.keys.remove(&k))
    }

    // A seed's files must also have stayed unchanged during the session.
    // Staged files are written by aria2 until it flushes its final piece map.
    pub fn checkpoint(&self, seeding: bool) -> Option<String> {
        let hash = self.payload()?;
        if !self.staged && (!seeding || self.before.clone()?.finalize() != hash.clone().finalize())
        {
            return None;
        }
        self.key(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_session_keys_are_one_use_and_fail_closed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("resume.json");
        let payload = temp.path().join("data");
        let control = temp.path().join("data.aria2");
        fs::write(&payload, "abc").unwrap();
        fs::write(&control, "map").unwrap();
        let watch = || {
            let mut w = Watch {
                identity: Sha1::new(),
                control: control.clone(),
                files: vec![payload.clone()],
                staged: false,
                before: None,
            };
            w.before = w.payload();
            w
        };
        let original = watch();
        let key = original.checkpoint(true).unwrap();
        let cache = Cache::open(path.clone(), false);
        cache.save(vec![key.clone()]).unwrap();
        let mut loaded = Cache::open(path.clone(), false);
        loaded.load();
        assert!(!path.exists());
        assert!(watch().consume(&mut loaded));
        assert!(!watch().consume(&mut loaded));
        let mut invalid = Cache::open(path.clone(), false);
        invalid.load();
        assert!(!watch().consume(&mut invalid));
        cache.save(vec![key.clone()]).unwrap();
        let mut recovered = Cache::open(path.clone(), true);
        recovered.load();
        assert!(!watch().consume(&mut recovered));
        fs::write(&path, "[").unwrap();
        let mut invalid = Cache::open(path.clone(), false);
        invalid.load();
        assert!(!watch().consume(&mut invalid));

        let mut loaded = Cache {
            pending: None,
            path: None,
            keys: HashSet::from([key]),
        };
        let mut changed = watch();
        changed.identity.update(b"changed selection");
        changed.before = changed.payload();
        assert!(!changed.consume(&mut loaded));
        fs::rename(&control, temp.path().join("other")).unwrap();
        assert!(!watch().consume(&mut loaded));
        fs::write(&control, "new").unwrap();
        assert!(!watch().consume(&mut loaded));
        let baseline = watch();
        let mut loaded = Cache {
            pending: None,
            path: None,
            keys: HashSet::from([baseline.checkpoint(true).unwrap()]),
        };
        let other = temp.path().join("replacement");
        fs::write(&other, "xyz").unwrap();
        fs::rename(&other, &payload).unwrap();
        assert!(!watch().consume(&mut loaded));
        assert!(baseline.checkpoint(true).is_none());
        assert!(original.checkpoint(false).is_none());
        fs::rename(&payload, &other).unwrap();
        std::os::unix::fs::symlink(&other, &payload).unwrap();
        assert!(watch().checkpoint(true).is_none());
    }
}
