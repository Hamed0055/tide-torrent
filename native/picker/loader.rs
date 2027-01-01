//! Copy and inspect torrent metadata away from the UI thread. Closing a picker
//! disconnects its command channel. Only this worker ever waits for a child.
use super::{Entry, parse};
use crate::{Msg, Notifier, Settings};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};
use tempfile::TempPath;

pub(super) struct Loaded {
    pub metadata: TempPath,
    pub entries: Vec<Entry>,
}
pub(super) struct Loader {
    skip: mpsc::Sender<()>,
    result: mpsc::Receiver<io::Result<Loaded>>,
}

impl Loader {
    pub fn start(
        link: String,
        folder: PathBuf,
        settings: Settings,
        mut notify: Option<Notifier>,
        skip_listing: bool,
    ) -> io::Result<Self> {
        let (tx, result) = mpsc::channel();
        let (skip, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("tide-files".into())
            .spawn(move || {
                let ready = load(&link, &folder, settings, &rx, skip_listing);
                if tx.send(ready).is_ok()
                    && let Some(tx) = &mut notify
                {
                    let _ = tx.try_send(Msg::Tick);
                }
            })?;
        Ok(Self { skip, result })
    }
    pub fn skip(&self) {
        let _ = self.skip.send(());
    }
    pub fn poll(&self) -> io::Result<Option<Loaded>> {
        match self.result.try_recv() {
            Ok(result) => result.map(Some),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(_) => Err(io::Error::other("Metadata worker stopped")),
        }
    }
}

fn aria() -> Command {
    let mut cmd = Command::new("aria2c");
    cmd.env("LC_ALL", "C")
        .args(["--no-conf", "--enable-color=false"])
        .arg(format!("--stop-with-process={}", std::process::id()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

// Skip can interrupt a listing, but a magnet still needs the metadata itself.
fn run(
    cmd: &mut Command,
    requests: &mpsc::Receiver<()>,
    skip: &mut bool,
    listing: bool,
) -> io::Result<()> {
    let mut child = cmd.spawn()?;
    let mut poll = Duration::from_millis(10);
    let ceiling = Duration::from_millis(if listing { 10 } else { 500 });
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else if listing {
                Err(io::Error::other("Invalid torrent"))
            } else {
                Err(io::Error::other(
                    "Could not fetch torrent metadata. Check the link and retry.",
                ))
            };
        }
        match requests.recv_timeout(poll) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Stay responsive for fast links, then back off on stalled magnets.
                poll = (poll * 2).min(ceiling);
                continue;
            }
            Ok(()) => {
                *skip = true;
                if !listing {
                    continue;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
        }
        let _ = child.kill();
        let _ = child.wait();
        return if listing && *skip {
            Ok(())
        } else {
            Err(io::Error::other("Canceled"))
        };
    }
}

fn load(
    link: &str,
    folder: &Path,
    settings: Settings,
    rx: &mpsc::Receiver<()>,
    mut skip: bool,
) -> io::Result<Loaded> {
    let scratch = tempfile::tempdir()?;
    let source = if Path::new(link).is_absolute() {
        PathBuf::from(link)
    } else {
        let mut cmd = aria();
        settings.configure(&mut cmd);
        if link.starts_with("magnet:") {
            cmd.args(["--bt-metadata-only=true", "--bt-save-metadata=true"]);
        } else {
            cmd.args([
                "--follow-torrent=false",
                "--follow-metalink=false",
                "--out=input.torrent",
                "--max-tries=2",
            ]);
        }
        cmd.current_dir(scratch.path()).arg("--").arg(link);
        run(&mut cmd, rx, &mut skip, false)?;
        fs::read_dir(scratch.path())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "torrent"))
            .ok_or_else(|| io::Error::other("No torrent metadata received"))?
    };
    if fs::metadata(&source)?.len() > crate::engine::MAX_METADATA {
        return Err(io::Error::other(
            "Torrent metadata exceeds the 46 MiB RPC limit",
        ));
    }
    // A picker owns this private file until confirmation. Cancel removes it.
    fs::create_dir_all(folder)?;
    let mut copy = tempfile::Builder::new()
        .suffix(".torrent")
        .tempfile_in(folder)?;
    io::copy(&mut fs::File::open(source)?, &mut copy)?;
    let metadata = copy.into_temp_path();
    let listing = scratch.path().join("listing");
    if !skip {
        let mut cmd = aria();
        cmd.args(["--show-files", "--"])
            .arg(&metadata)
            .stdout(fs::File::create(&listing)?);
        run(&mut cmd, rx, &mut skip, true)?;
    }
    let entries = if skip {
        Vec::new()
    } else {
        parse(&String::from_utf8_lossy(&fs::read(listing)?))
            .ok_or_else(|| io::Error::other("Invalid torrent"))?
    };
    Ok(Loaded { metadata, entries })
}

// Legacy Download all plans may have bypassed the original listing.
pub(crate) fn list_local(metadata: &Path) -> io::Result<Vec<(String, u64)>> {
    if !metadata.is_absolute() || fs::metadata(metadata)?.len() > crate::engine::MAX_METADATA {
        return Err(io::Error::other("Invalid metadata file"));
    }
    let out = aria()
        .args(["--show-files", "--"])
        .arg(metadata)
        .stdout(Stdio::piped())
        .output()?;
    if out.status.success()
        && let Some(entries) = parse(&String::from_utf8_lossy(&out.stdout))
    {
        return Ok(entries
            .into_iter()
            .map(|entry| (entry.path, entry.bytes))
            .collect());
    }
    Err(io::Error::other("Could not read the torrent file list"))
}
