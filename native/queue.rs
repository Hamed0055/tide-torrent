use super::{App, Job, Msg};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::PathBuf,
};

pub struct Queue {
    path: PathBuf,
    _lock: File,
    recovered: bool,
}
impl Drop for Queue {
    fn drop(&mut self) {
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
            },
            jobs,
        ))
    }
    fn save(&mut self, jobs: &[Job]) -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        {
            let mut writer = io::BufWriter::new(&mut tmp);
            serde_json::to_writer(&mut writer, jobs)?;
            writer.flush()?;
        }
        tmp.as_file().sync_all()?;
        let parent = self.path.parent().unwrap();
        if !self.recovered && self.path.try_exists()? {
            // Keep the previous inode without serializing the file list twice.
            let dir = tempfile::tempdir_in(parent)?;
            let link = dir.path().join("previous");
            if fs::hard_link(&self.path, &link).is_err() {
                fs::copy(&self.path, &link)?;
            }
            fs::rename(link, self.path.with_extension("previous.json"))?;
        }
        tmp.persist(&self.path)?;
        self.recovered = false;
        File::open(parent)?.sync_all()?;
        Ok(())
    }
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
            && let Err(e) = q.save(&self.jobs)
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
            if job.status != "Checking files"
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
    app.add().unwrap();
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
    app.add().unwrap();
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
