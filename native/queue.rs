use super::{App, Job, Msg};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

pub struct Queue {
    path: PathBuf,
    _lock: File,
    recovered: bool,
    writer: Option<(mpsc::Sender<Vec<u8>>, thread::JoinHandle<()>)>,
}
impl Drop for Queue {
    fn drop(&mut self) {
        // Flush the last queued snapshot before another instance can take the lock.
        if let Some((tx, handle)) = self.writer.take() {
            drop(tx);
            let _ = handle.join();
        }
        let _ = self._lock.unlock();
    }
}
impl Queue {
    pub fn settings_path(&self) -> PathBuf {
        self.path.with_file_name("settings.json")
    }
    pub fn metadata_dir(&self) -> PathBuf {
        self.path.with_file_name("metadata")
    }
    fn open(path: PathBuf) -> io::Result<(Self, Vec<Job>)> {
        fs::create_dir_all(path.parent().unwrap())?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock().map_err(|e| {
            io::Error::other(format!("Cannot lock queue. Is Tide already open? {e}"))
        })?;
        let mut recovered = false;
        let jobs = match File::open(&path) {
            Ok(file) => match serde_json::from_reader(io::BufReader::new(file)) {
                Ok(jobs) => jobs,
                Err(e) if !e.is_io() => {
                    // Never replace an unreadable primary unless its backup parses.
                    let backup = File::open(path.with_extension("previous.json")).map_err(|_| e)?;
                    let jobs = serde_json::from_reader(io::BufReader::new(backup))?;
                    let mut damaged = tempfile::Builder::new()
                        .prefix("queue-damaged-")
                        .suffix(".json")
                        .tempfile_in(path.parent().unwrap())?;
                    io::copy(&mut File::open(&path)?, &mut damaged)?;
                    damaged.as_file().sync_all()?;
                    damaged.keep()?;
                    recovered = true;
                    jobs
                }
                Err(e) => return Err(e.into()),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok((
            Self {
                path,
                _lock: lock,
                recovered,
                writer: None,
            },
            jobs,
        ))
    }
    fn save(&mut self, jobs: &[Job], notify: Option<crate::Notifier>) -> io::Result<()> {
        let bytes = serde_json::to_vec(jobs)?;
        // Recovery must replace the damaged primary before returning to the UI.
        if self.recovered || notify.is_none() && self.writer.is_none() {
            return write_snapshot(&self.path, &mut self.recovered, &bytes);
        }
        if self.writer.is_none() {
            let mut notify = notify.unwrap();
            let (tx, rx) = mpsc::channel::<Vec<u8>>();
            let path = self.path.clone();
            let worker = thread::Builder::new()
                .name("tide-queue".into())
                .spawn(move || {
                    let mut recovered = false;
                    while let Ok(bytes) = rx.recv() {
                        // Only the most recent pending snapshot needs a disk flush.
                        let latest = rx.try_iter().last().unwrap_or(bytes);
                        if let Err(e) = write_snapshot(&path, &mut recovered, &latest) {
                            let _ = notify.try_send(Msg::QueueError(e.to_string()));
                        }
                    }
                })?;
            self.writer = Some((tx, worker));
        }
        self.writer
            .as_ref()
            .unwrap()
            .0
            .send(bytes)
            .map_err(|_| io::Error::other("Queue writer stopped"))
    }
}

fn write_snapshot(path: &Path, recovered: &mut bool, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap();
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    if !*recovered && path.try_exists()? {
        // Keep the previous inode without serializing the file list twice.
        let dir = tempfile::tempdir_in(parent)?;
        let link = dir.path().join("previous");
        if fs::hard_link(path, &link).is_err() {
            fs::copy(path, &link)?;
        }
        fs::rename(link, path.with_extension("previous.json"))?;
    }
    tmp.persist(path)?;
    *recovered = false;
    File::open(parent)?.sync_all()?;
    Ok(())
}
impl App {
    pub fn boot(tx: crate::Notifier) -> Self {
        let mut app = Self::new();
        app.notify = Some(tx);
        let result = super::storage::config()
            .ok_or_else(|| io::Error::other("No config directory"))
            .and_then(|p| app.restore(p.with_file_name("queue.json")));
        if let Err(e) = result {
            app.error = format!("Queue unavailable: {e}")
        }
        for link in crate::open::inputs() {
            app.append(&link);
        }
        app
    }
    pub fn restore(&mut self, path: PathBuf) -> io::Result<()> {
        let (store, jobs) = Queue::open(path)?;
        self.settings = crate::Settings::read(&store.settings_path())?;
        let recovered = store.recovered;
        self.backend.cache =
            crate::resume::Cache::open(store.path.with_file_name("resume.json"), recovered);
        self.queue = Some(store);
        self.jobs = jobs;
        self.composing = self.jobs.is_empty() || !self.input.text().trim().is_empty();
        for job in &mut self.jobs {
            if recovered {
                // An older snapshot may contain work the user already stopped.
                match job.status.as_str() {
                    "Running" | "Queued" | "Checking files" | "Fetching metadata" => {
                        job.status = "Paused".into()
                    }
                    "Choose files" => job.status = "Stopped".into(),
                    "Moving" => job.status = "Move interrupted".into(),
                    _ => (),
                }
                continue;
            }
            match job.status.as_str() {
                "Running" | "Fetching metadata" | "Checking files" => job.status = "Queued".into(),
                "Moving" if job.stage.as_ref().is_some_and(|p| p.is_dir()) => job.begin_move(),
                "Moving" => {
                    job.status = "Move interrupted".into();
                    job.detail = "Check destination before retrying".into();
                }
                _ => (),
            }
        }
        if recovered {
            self.error = "Recovered the previous queue. Review paused transfers before resuming. The damaged file was saved.".into();
            self.checkpoint();
        } else {
            self.update(Msg::Tick);
        }
        Ok(())
    }
    pub fn checkpoint(&mut self) {
        if let Some(q) = &mut self.queue
            && let Err(e) = q.save(&self.jobs, self.notify.clone())
        {
            self.error = format!("Queue save failed: {e}");
        }
    }
}
impl Drop for App {
    fn drop(&mut self) {
        if self.queue.is_none() {
            return;
        }
        // Preserve user intent before signalling workers, including paused ones.
        self.checkpoint();
        self.backend.shutdown();
        let mut moved = false;
        for job in &mut self.jobs {
            if matches!(job.disk_task, Some(crate::job::DiskTask::Move(_)))
                && let Some(handle) = job.disk_task.take()
            {
                job.finish_disk_task(handle);
                moved = true;
            }
        }
        if moved {
            self.checkpoint();
        }
    }
}

#[test]
fn history_and_lock() {
    use iced::widget::text_editor;
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("queue.json");
    let mut app = App::new();
    app.restore(file.clone()).unwrap();
    assert!(Queue::open(file.clone()).is_err());
    app.temp.clear();
    app.dir = root.path().display().to_string();
    app.input = text_editor::Content::with_text(
        "https://example.org/a.torrent\nhttps://example.org/b.torrent\nhttps://example.org/c.torrent",
    );
    app.add(false).unwrap();
    for (j, status) in app.jobs.iter_mut().zip(["Done", "Stopped", "Paused"]) {
        j.status = status.into()
    }
    drop(app);
    let mut app = App::new();
    app.restore(file.clone()).unwrap();
    assert!(app.jobs.iter().all(|j| j.run.is_none()));
    app.update(Msg::Remove(0));
    drop(app);
    let (_, jobs) = Queue::open(file).unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].status, "Stopped");
    assert_eq!(jobs[1].status, "Paused");
}

#[test]
fn damaged_queue_recovers_without_starting_old_transfers() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queue.json");
    let mut app = App::new();
    app.restore(path.clone()).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.append("https://example.org/file.torrent");
    app.add(false).unwrap();
    app.jobs[0].status = "Running".into();
    app.checkpoint();
    app.jobs.clear();
    drop(app);
    fs::write(&path, "[broken").unwrap();
    let mut app = App::new();
    app.restore(path.clone()).unwrap();
    assert_eq!(app.jobs[0].status, "Paused");
    assert!(app.jobs[0].run.is_none() && !app.error.is_empty());
    assert!(root.path().read_dir().unwrap().flatten().any(|f| {
        f.file_name()
            .to_string_lossy()
            .starts_with("queue-damaged-")
            && fs::read(f.path()).unwrap() == b"[broken"
    }));
    drop(app);
    assert_eq!(Queue::open(path).unwrap().1[0].status, "Paused");
}

#[test]
fn no_valid_backup_leaves_damaged_queue_alone() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queue.json");
    fs::write(&path, "[").unwrap();
    fs::write(path.with_extension("previous.json"), "bad").unwrap();
    assert!(App::new().restore(path.clone()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"[");
}

#[test]
fn background_writer_flushes_latest_snapshot_before_unlock() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("queue.json");
    let (tx, mut rx) = iced::futures::channel::mpsc::channel(8);
    let mut app = App::new();
    app.notify = Some(tx);
    app.restore(file.clone()).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.append("https://example.org/pending.torrent");
    app.add(false).unwrap();
    app.jobs[0].status = "Paused".into();
    for n in 0..50 {
        app.jobs[0].detail = format!("State {n}");
        app.checkpoint();
    }
    drop(app);
    assert!(rx.try_recv().is_err());
    let (_lock, jobs) = Queue::open(file).unwrap();
    assert_eq!(jobs[0].status, "Paused");
    assert_eq!(jobs[0].detail, "State 49");
}
