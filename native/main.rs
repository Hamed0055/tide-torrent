mod desktop;
mod engine;
mod job;
mod list;
mod open;
mod picker;
mod queue;
mod rpc;
mod settings;
mod stats;
mod storage;
#[cfg(test)]
mod tests;
mod tray;
mod verify;
mod view;

use desktop::Desktop;
use engine::{SEEDS, Transfer, hash, magnet_for, validate};
use iced::{Subscription, widget::text_editor};
use settings::Settings;
use std::{borrow::Cow, collections::HashSet, path::Path, time::Duration};

fn duplicate_key(link: &str) -> Cow<'_, str> {
    match hash(link) {
        Some(id) => Cow::Owned(id.to_ascii_lowercase()),
        None => Cow::Borrowed(link),
    }
}

// Resolve the desktop's monospace alias once. Minimal desktops may lack fc-match.
fn ui_font() -> iced::Font {
    static FAMILY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let family = FAMILY.get_or_init(|| {
        let output = std::process::Command::new("fc-match")
            .args(["-f", "%{family[0]}", "monospace"])
            .output()
            .ok()?;
        let name = String::from_utf8(output.stdout).ok()?;
        (output.status.success() && !name.trim().is_empty()).then_some(name)
    });
    family
        .as_deref()
        .map(iced::Font::with_name)
        .unwrap_or(iced::Font::MONOSPACE)
}

fn main() -> iced::Result {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!("Tide {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if open::forwarded() {
        return Ok(());
    }
    iced::daemon(Desktop::boot, Desktop::update, Desktop::view)
        .default_font(ui_font())
        .title(Desktop::title)
        .subscription(Desktop::subscription)
        .run()
}

type Notifier = iced::futures::channel::mpsc::Sender<Msg>;
struct App {
    backend: engine::Backend,
    notify: Option<Notifier>,
    can_hide: bool,
    composing: bool,
    settings: Settings,
    draft: Option<Settings>,
    logo: iced::widget::image::Handle,
    next_batch: usize,
    queue: Option<queue::Queue>,
    input: text_editor::Content,
    dir: String,
    temp: String,
    seed: &'static str,
    jobs: Vec<Job>,
    list: list::List,
    error: String,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Job {
    #[serde(skip)]
    expanded: bool,
    #[serde(default)]
    plan: Option<picker::Plan>,
    #[serde(default)]
    all_files: bool,
    #[serde(skip)]
    fetch: Option<picker::Picker>,
    #[serde(skip)]
    batch: usize,
    #[serde(skip)]
    skip_listing: bool,
    link: String,
    dir: String,
    temp: String,
    seed: String,
    #[serde(skip)]
    run: Option<Transfer>,
    stage: Option<std::path::PathBuf>,
    #[serde(skip)]
    disk_task: Option<std::thread::JoinHandle<std::io::Result<u64>>>,
    stats: stats::Stats,
    reseed: bool,
    status: String,
    detail: String,
}
#[derive(Debug, Clone)]
enum Msg {
    Compose(bool),
    Background,
    Settings,
    Draft(Settings),
    Apply(Settings),
    Edit(text_editor::Action),
    Dir(String),
    Temp(String),
    DropFile(std::path::PathBuf),
    Open(String),
    Seed(&'static str),
    Add,
    AddAll,
    Files(usize, picker::Action),
    ShowFiles(usize),
    RetryAll(usize),
    QueueError(String),
    Tick,
    Pause(usize),
    PauseMatches(bool),
    Search(String),
    ResetList,
    Filter(&'static str),
    Page(usize),
    Details(usize),
    Stop(usize),
    Folder(usize),
    Retry(usize),
    Magnet(usize),
    Remove(usize),
}
const METADATA_SLOTS: usize = 3;

impl App {
    fn new() -> Self {
        let home = std::env::var("HOME").unwrap_or_default();
        let dir = format!("{home}/Downloads");
        let (dir, temp) = storage::config()
            .and_then(|p| storage::load(&p))
            .unwrap_or_else(|| {
                (
                    if home.is_empty() { String::new() } else { dir },
                    String::new(),
                )
            });
        Self {
            notify: None,
            backend: engine::Backend::default(),
            can_hide: false,
            composing: true,
            settings: Settings::default(),
            draft: None,
            logo: iced::widget::image::Handle::from_bytes(
                include_bytes!("tide-toolbar.png").as_slice(),
            ),
            input: text_editor::Content::new(),
            dir,
            temp,
            seed: SEEDS[0],
            jobs: vec![],
            list: list::List::default(),
            queue: None,
            next_batch: 0,
            error: String::new(),
        }
    }
    fn refresh_interval(&self, focused: bool, hidden: bool) -> Option<Duration> {
        if self.jobs.iter().any(|j| {
            j.disk_task.is_some() || j.run.as_ref().is_some_and(|t| t.stopping || t.drained())
        }) {
            return Some(Duration::from_millis(500));
        }
        // Workers wake us directly. Keep a slow fallback if the event channel was full.
        if self.jobs.iter().any(Job::fetching) && !focused {
            return Some(Duration::from_secs(5));
        }
        if hidden
            || !self.jobs.iter().any(Job::fetching)
                && !self
                    .jobs
                    .iter()
                    .any(|j| j.run.as_ref().is_some_and(|t| !t.paused))
        {
            return None;
        }
        if !focused || self.draft.is_some() {
            return Some(Duration::from_secs(5));
        }
        Some(Duration::from_secs(1))
    }
    fn subscription(&self, focused: bool, hidden: bool) -> Subscription<Msg> {
        if self.queue.is_none() {
            return Subscription::none();
        }
        let drop_files = iced::event::listen_with(|event, _, _| match event {
            iced::Event::Window(iced::window::Event::FileDropped(path)) => {
                Some(Msg::DropFile(path))
            }
            _ => None,
        });
        if let Some(interval) = self.refresh_interval(focused, hidden) {
            Subscription::batch([drop_files, iced::time::every(interval).map(|_| Msg::Tick)])
        } else {
            drop_files
        }
    }
    fn append(&mut self, link: &str) {
        self.composing = true;
        let current = self.input.text();
        self.input = text_editor::Content::with_text(&format!(
            "{}{}{}",
            current.trim_end(),
            if current.trim().is_empty() { "" } else { "\n" },
            link
        ));
    }
    fn add(&mut self, all: bool) -> Result<(), String> {
        self.next_batch += 1;
        let mut batch = vec![];
        let input = self.input.text();
        let mut seen: HashSet<_> = self
            .jobs
            .iter()
            .filter(|j| {
                j.dir == self.dir
                    && (j.fetch.is_some()
                        || j.run.is_some()
                        || j.disk_task.is_some()
                        || matches!(j.status.as_str(), "Queued" | "Paused" | "Choose files"))
            })
            .map(|j| duplicate_key(&j.link))
            .collect();
        for link in input.lines().map(str::trim).filter(|s| !s.is_empty()) {
            validate(link)?;
            if !seen.insert(duplicate_key(link)) {
                continue;
            }
            batch.push(Job {
                expanded: false,
                link: link.into(),
                dir: self.dir.clone(),
                seed: self.seed.into(),
                run: None,
                temp: self.temp.clone(),
                stage: None,
                disk_task: None,
                stats: stats::Stats::default(),
                reseed: false,
                status: if all { "Queued" } else { "Choose files" }.into(),
                plan: None,
                all_files: all,
                batch: self.next_batch,
                skip_listing: false,
                fetch: None,
                detail: String::new(),
            });
        }
        if batch.is_empty() {
            return Err("Enter a new link or torrent path".into());
        }
        storage::folders(&self.dir, &self.temp).map_err(|e| e.to_string())?;
        self.list = list::List::default();
        self.jobs.extend(batch);
        self.input = text_editor::Content::new();
        self.composing = !all;
        Ok(())
    }
    fn apply(&mut self, next: Settings) -> Result<(), String> {
        if let Some(queue) = &self.queue {
            next.save(&queue.settings_path())
                .map_err(|e| format!("Could not save settings: {e}"))?;
        }
        let reconnect = self.settings.limited != next.limited;
        let update_limits = self.settings.connection_changes(next);
        self.settings = next;
        self.draft = None;
        if reconnect {
            self.backend.reset();
            for job in &mut self.jobs {
                if job.status == "Choose files" {
                    if job.fetching() {
                        job.fetch = None;
                    }
                    continue;
                }
                let fetching = job.fetch.take().is_some();
                let running = job.run.take().is_some() && job.status == "Running";
                if fetching || running {
                    job.status = "Queued".into();
                }
            }
        } else if update_limits {
            self.backend.limits(next).map_err(|e| e.to_string())?;
            for job in &mut self.jobs {
                if let Some(t) = &mut job.run {
                    t.settings = next;
                }
            }
        }
        Ok(())
    }
    fn update(&mut self, msg: Msg) {
        if !cfg!(test) && self.queue.is_none() {
            return;
        }
        let mut changed = !matches!(msg, Msg::Tick);
        let result = match msg {
            Msg::QueueError(error) => {
                self.error = format!("Queue save failed: {error}");
                return;
            }
            Msg::Background | Msg::ShowFiles(_) => return,
            Msg::Compose(show) => {
                self.composing = show;
                return;
            }
            Msg::Settings => {
                self.draft = if self.draft.is_some() {
                    None
                } else {
                    Some(self.settings)
                };
                return;
            }
            Msg::Draft(d) => {
                self.draft = Some(d);
                return;
            }
            Msg::Apply(next) => self.apply(next),
            Msg::Edit(a) => {
                self.input.perform(a);
                return;
            }
            Msg::Dir(d) => {
                self.dir = d;
                return;
            }
            Msg::Temp(d) => {
                self.temp = d;
                return;
            }
            Msg::Open(input) => {
                self.append(&input);
                return;
            }
            Msg::DropFile(path) => {
                self.append(&path.to_string_lossy());
                return;
            }
            Msg::Seed(s) => {
                self.seed = s;
                return;
            }
            Msg::Add | Msg::AddAll => self.add(matches!(msg, Msg::AddAll)).and_then(|_| {
                if !cfg!(test)
                    && let Some(file) = storage::config()
                {
                    storage::save(&file, &self.dir, &self.temp)
                        .map_err(|e| format!("Queued, but could not remember folders: {e}"))?;
                }
                Ok(())
            }),
            Msg::Files(id, ref action) => {
                use picker::Action;
                let Some(i) = self
                    .jobs
                    .iter()
                    .position(|j| j.picker().is_some_and(|p| p.id == id))
                else {
                    return;
                };
                let job = &mut self.jobs[i];
                let p = job.fetch.as_mut().unwrap();
                match action {
                    Action::Cancel => {
                        self.jobs.remove(i);
                    }
                    Action::All if p.loading() => {
                        job.all_files = true;
                        job.skip_listing = true;
                        if p.waiting() {
                            job.fetch = None;
                            job.status = "Queued".into();
                        } else {
                            p.skip();
                            job.status = "Fetching metadata".into();
                        }
                    }
                    Action::Download | Action::All => {
                        match p.confirm(matches!(action, Action::All)) {
                            Ok(plan) => {
                                job.all_files = matches!(action, Action::All);
                                job.plan = Some(plan);
                                job.status = "Queued".into();
                                job.fetch = None;
                            }
                            Err(e) => {
                                p.error = e.to_string();
                                return;
                            }
                        }
                    }
                    other => {
                        p.change(other.clone());
                        return;
                    }
                }
                if !matches!(action, Action::Cancel) && self.input.text().trim().is_empty() {
                    self.composing = false;
                }
                Ok(())
            }
            Msg::RetryAll(i) => {
                let job = &mut self.jobs[i];
                if job.status == "Metadata failed" {
                    job.all_files = true;
                    job.skip_listing = true;
                    job.status = "Queued".into();
                }
                Ok(())
            }
            Msg::ResetList => {
                self.list = list::List::default();
                return;
            }
            Msg::Search(query) => {
                self.list.query = query;
                self.list.page = 0;
                return;
            }
            Msg::Filter(filter) => {
                self.list.filter = (filter != "All").then_some(filter);
                self.list.page = 0;
                return;
            }
            Msg::Page(page) => {
                self.list.page = page;
                return;
            }
            Msg::Details(i) => {
                self.jobs[i].expanded = !self.jobs[i].expanded;
                return;
            }
            Msg::PauseMatches(pause) => self.pause_matches(pause),
            Msg::Pause(i) => {
                let job = &mut self.jobs[i];
                job.set_paused(job.status != "Paused")
            }
            Msg::Folder(i) => {
                let job = &self.jobs[i];
                let folder = job
                    .stage
                    .as_deref()
                    .filter(|p| p.is_dir())
                    .unwrap_or(Path::new(&job.dir));
                self.error = storage::open_folder(folder)
                    .err()
                    .map(|e| format!("Cannot open folder: {e}"))
                    .unwrap_or_default();
                return;
            }
            Msg::Stop(i) => {
                let job = &mut self.jobs[i];
                job.fetch = None;
                job.run
                    .as_mut()
                    .map_or(Ok(()), Transfer::stop)
                    .map(|_| job.status = "Stopped".into())
                    .map_err(|e| e.to_string())
            }
            Msg::Remove(i) => {
                if self.jobs[i].run.is_none() && self.jobs[i].disk_task.is_none() {
                    self.jobs.remove(i);
                }
                Ok(())
            }
            Msg::Magnet(i) => {
                let job = &mut self.jobs[i];
                if let Some(link) = magnet_for(&job.link) {
                    job.link = link;
                    job.plan = None;
                    job.status = "Choose files".into();
                }
                Ok(())
            }
            Msg::Retry(i) => {
                if matches!(
                    self.jobs[i].status.as_str(),
                    "Move failed" | "Move interrupted"
                ) && self.jobs[i].stage.as_ref().is_some_and(|s| s.is_dir())
                {
                    self.jobs[i].begin_move()
                } else if self.jobs[i].plan.is_none() && !self.jobs[i].all_files {
                    self.jobs[i].status = "Choose files".into();
                } else {
                    if self.jobs[i].status == "Done" {
                        self.jobs[i].reseed = false;
                    }
                    self.jobs[i].status = "Queued".into();
                }
                Ok(())
            }
            Msg::Tick => {
                for job in &mut self.jobs {
                    if let Some(fetch) = &mut job.fetch {
                        match fetch.poll() {
                            Ok(()) if fetch.loading() || !job.all_files => continue,
                            Ok(()) => match fetch.confirm(true) {
                                Ok(plan) => {
                                    job.plan = Some(plan);
                                    job.status = "Queued".into();
                                }
                                Err(e) => job.metadata_error(e),
                            },
                            Err(e) => job.metadata_error(e),
                        }
                        job.fetch = None;
                        changed = true;
                    }
                    if let Some(handle) = &job.disk_task {
                        if !handle.is_finished() {
                            continue;
                        }
                        changed = true;
                        let handle = job.disk_task.take().unwrap();
                        job.finish_disk_task(handle);
                    }
                    if let Some(t) = &mut job.run {
                        let mut state = t.snapshot.lock().unwrap();
                        if let Some(error) = state.limits_error.take() {
                            job.detail = error;
                            changed = true;
                        }
                        if let Some((paused, error)) = state.control_error.take() {
                            t.paused = paused;
                            t.stopping = false;
                            job.status = if paused { "Paused" } else { "Running" }.into();
                            job.detail = error;
                            changed = true;
                        }
                        if state.stats.seed && !job.stats.seed && job.stage.is_none() {
                            job.reseed = true;
                            changed = true;
                        }
                        job.stats.update_from(&state.stats);
                        let Some(outcome) = state.outcome.take() else {
                            continue;
                        };
                        drop(state);
                        job.detail.clear();
                        match outcome {
                            engine::Outcome::Complete => {
                                job.stats.pct = 100.;
                                if job.stage.is_some() {
                                    job.begin_move()
                                } else {
                                    job.status = "Done".into();
                                }
                            }
                            engine::Outcome::Stopped => job.status = "Stopped".into(),
                            engine::Outcome::Failed(reason) => {
                                if job.status != "Paused" {
                                    job.status = "Failed".into();
                                }
                                job.detail = reason;
                            }
                        }
                        changed = true;
                        job.run = None;
                    }
                }
                Ok(())
            }
        };
        if !matches!(msg, Msg::Tick) {
            self.error = result.err().unwrap_or_default()
        }
        if self.schedule() || changed {
            self.checkpoint()
        }
    }

    // Each submission owns a chooser. A multiline paste advances through
    // that window one torrent at a time instead of opening a window per line.
    fn schedule_metadata(&mut self) -> bool {
        let mut batches = HashSet::new();
        let mut active = self.jobs.iter().filter(|j| j.fetching()).count();
        let mut changed = false;
        for job in &mut self.jobs {
            let interactive = job.status == "Choose files";
            if interactive {
                if !batches.insert(job.batch) {
                    continue;
                }
            } else if job.status != "Queued"
                || !job.all_files
                || job.plan.is_some()
                || active >= METADATA_SLOTS
            {
                continue;
            }
            let picker = job.fetch.get_or_insert_with(picker::Picker::empty);
            if !picker.waiting() || active >= METADATA_SLOTS {
                continue;
            }
            let folder = self
                .queue
                .as_ref()
                .map(queue::Queue::metadata_dir)
                .unwrap_or_else(std::env::temp_dir);
            match picker.start(
                job.link.clone(),
                folder,
                self.settings,
                self.notify.clone(),
                job.skip_listing,
            ) {
                Ok(()) => {
                    active += 1;
                    if !interactive {
                        job.status = "Fetching metadata".into();
                        job.detail.clear();
                        changed = true;
                    }
                }
                Err(e) => {
                    job.fetch = None;
                    job.metadata_error(e);
                    batches.remove(&job.batch);
                    changed = true;
                }
            }
        }
        changed
    }

    fn schedule(&mut self) -> bool {
        const DOWNLOAD_SLOTS: usize = 3;
        let mut changed = self.schedule_metadata();
        let mut active = self
            .jobs
            .iter()
            .filter(|j| {
                j.run.as_ref().is_some_and(|t| !t.paused && !j.stats.seed) || j.disk_task.is_some()
            })
            .count();
        for job in &mut self.jobs {
            if job.status == "Queued" {
                if job.all_files && job.plan.is_none()
                    || active >= DOWNLOAD_SLOTS && !(job.run.is_some() && job.stats.seed)
                {
                    continue;
                }
                changed = true;
                job.detail.clear();
                if let Some(t) = &mut job.run {
                    debug_assert!(t.paused);
                    debug_assert!(!t.settings.connection_changes(self.settings));
                    match t.pause() {
                        Ok(()) => {
                            job.status = "Running".into();
                            if !job.stats.seed {
                                active += 1;
                            }
                        }
                        Err(e) => {
                            job.status = "Paused".into();
                            job.detail = e.to_string();
                        }
                    }
                    continue;
                }
                match job.prepare() {
                    Ok(false) => {
                        active += 1;
                        continue;
                    }
                    Err(e) => {
                        job.status = "File conflict".into();
                        job.detail = e.to_string();
                        continue;
                    }
                    Ok(true) => (),
                }
                match job.start(&mut self.backend, self.settings, self.notify.clone()) {
                    Ok(t) => {
                        job.run = Some(t);
                        job.status = "Running".into();
                        active += 1
                    }
                    Err(e) => {
                        job.status = "Failed".into();
                        job.detail = e.to_string()
                    }
                }
            }
        }
        changed
    }
}
