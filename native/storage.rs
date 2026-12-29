use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

pub fn config() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("tide-torrent/paths"))
}
pub fn load(file: &Path) -> Option<(String, String)> {
    let data = fs::read_to_string(file).ok()?;
    let (dest, temp) = data.split_once('\n')?;
    Some((dest.into(), temp.into()))
}
pub fn save(file: &Path, dest: &str, temp: &str) -> io::Result<()> {
    let parent = file.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    write!(f, "{dest}\n{temp}")?;
    f.persist(file)?;
    Ok(())
}

pub fn finish(stage: &Path, dest: &Path) -> io::Result<u64> {
    let mut size = 0;
    for item in fs::read_dir(stage)? {
        let item = item?;
        let target = dest.join(item.file_name());
        if target.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("Already exists: {}", target.display()),
            ));
        }
        // GNU mv handles cross-device copies and refuses destination races.
        let result = Command::new("mv")
            .args(["-T", "--update=none-fail", "--"])
            .arg(item.path())
            .arg(&target)
            .output()?;
        if !result.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&result.stderr).into_owned(),
            ));
        }
        size += bytes(&target);
    }
    fs::remove_dir(stage)?;
    Ok(size)
}
fn bytes(path: &Path) -> u64 {
    let Ok(m) = path.symlink_metadata() else {
        return 0;
    };
    if m.is_dir() {
        fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| bytes(&e.path()))
            .sum()
    } else if m.is_file() && path.extension().is_none_or(|ext| ext != "torrent") {
        m.len()
    } else {
        0
    }
}

#[test]
fn paths_and_move() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("sub/paths");
    save(&config, "/a b", "/c").unwrap();
    assert_eq!(load(&config), Some(("/a b".into(), "/c".into())));
    let stage = root.path().join("stage");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("file"), b"data").unwrap();
    fs::write(root.path().join("file"), b"original").unwrap();
    assert!(finish(&stage, root.path()).is_err());
    assert_eq!(fs::read(root.path().join("file")).unwrap(), b"original");
    let dest = root.path().join("dest");
    fs::create_dir(&dest).unwrap();
    assert_eq!(finish(&stage, &dest).unwrap(), 4);
    assert_eq!(fs::read(dest.join("file")).unwrap(), b"data");
    assert!(!stage.exists());
}

pub fn folders(dest: &str, temp: &str) -> io::Result<()> {
    let paths = [dest, temp];
    if !Path::new(dest).is_absolute() || (!temp.is_empty() && !Path::new(temp).is_absolute()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use full paths for Save in and Temporary folder",
        ));
    }
    for path in paths.into_iter().filter(|p| !p.is_empty()) {
        fs::create_dir_all(path)
            .map_err(|e| io::Error::new(e.kind(), format!("Cannot create folder {path}: {e}")))?;
    }
    Ok(())
}

#[test]
fn create_missing_folders() {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("folder with spaces/nested");
    let temp = root.path().join("unfinished");
    let d = dest.to_str().unwrap();
    assert!(folders(d, "relative").is_err());
    assert!(!dest.exists());
    folders(d, temp.to_str().unwrap()).unwrap();
    assert!(dest.is_dir() && temp.is_dir());
    folders(d, "").unwrap();
    fs::write(dest.join("occupied"), "keep").unwrap();
    assert!(folders(&format!("{d}/occupied"), "").is_err());
}

pub fn open_folder(folder: &Path) -> io::Result<()> {
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(io::Error::other("Download folder is missing"));
    }
    let mut child = Command::new("xdg-open").arg(folder).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
