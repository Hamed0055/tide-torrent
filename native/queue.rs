use super::{App, Job, Msg};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::PathBuf,
};

pub struct Queue {
    path: PathBuf,
    _lock: File,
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
        let jobs = match File::open(&path) {
            Ok(file) => serde_json::from_reader(io::BufReader::new(file))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok((Self { path, _lock: lock }, jobs))
    }
    fn save(&self, jobs: &[Job]) -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        {
            let mut writer = io::BufWriter::new(&mut tmp);
            serde_json::to_writer(&mut writer, jobs)?;
            writer.flush()?;
        }
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path)?;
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
        self.queue = Some(store);
        self.jobs = jobs;
        self.composing = self.jobs.is_empty() || !self.input.text().trim().is_empty();
        for job in &mut self.jobs {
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
        self.update(Msg::Tick);
        Ok(())
    }
    pub fn checkpoint(&mut self) {
        if let Some(q) = &self.queue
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
        for job in &mut self.jobs {
            if job.status != "Checking files"
                && let Some(handle) = job.disk_task.take()
            {
                job.finish_disk_task(handle);
            }
        }
        self.checkpoint();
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
