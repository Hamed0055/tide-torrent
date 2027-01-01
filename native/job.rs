//! Preparation, staging and backend lifecycle of a single torrent.
use crate::{
    Job, Notifier, Settings,
    engine::{Transfer, hash},
    stats, storage, verify,
};
use std::{borrow::Cow, io, path::Path, thread::JoinHandle};

pub(crate) enum DiskTask {
    Move(JoinHandle<io::Result<u64>>),
    Check(JoinHandle<io::Result<u64>>),
    Inspect(JoinHandle<io::Result<verify::Report>>),
}

impl DiskTask {
    pub fn is_finished(&self) -> bool {
        match self {
            Self::Move(h) | Self::Check(h) => h.is_finished(),
            Self::Inspect(h) => h.is_finished(),
        }
    }
}

impl Job {
    pub fn can_recheck(&self) -> bool {
        self.plan.is_some()
            && self.disk_task.is_none()
            && self
                .run
                .as_ref()
                .is_none_or(|t| !t.stopping && (t.paused || !self.stats.checking))
            && !matches!(
                self.status.as_str(),
                "Moving" | "Move failed" | "Move interrupted"
            )
    }

    pub fn recheck(&mut self) -> io::Result<()> {
        if !self.can_recheck() {
            return Ok(());
        }
        if let Some(t) = &self.run
            && !t.paused
        {
            t.recheck()?;
            self.stats.checking = true;
            self.stats.verified = 0;
        } else {
            // An offline audit must not announce, start a paused torrent,
            // publish staged files, or change the user's persisted intent.
            let plan = self.plan.clone().unwrap();
            let dir = self
                .stage
                .clone()
                .unwrap_or_else(|| self.dir.clone().into());
            let task = std::thread::Builder::new().spawn(move || verify::inspect(plan, dir))?;
            self.disk_task = Some(DiskTask::Inspect(task));
        }
        self.detail.clear();
        Ok(())
    }

    pub fn picker(&self) -> Option<&crate::picker::Picker> {
        self.fetch
            .as_ref()
            .filter(|_| self.status == "Choose files")
    }

    pub fn fetching(&self) -> bool {
        self.fetch
            .as_ref()
            .is_some_and(|p| p.loading() && !p.waiting())
    }

    pub fn metadata_error(&mut self, e: std::io::Error) {
        self.detail = e.to_string();
        self.status = if self.detail == "Invalid torrent" {
            "Invalid torrent"
        } else {
            "Metadata failed"
        }
        .into();
    }

    pub(crate) fn label(&self) -> String {
        let name = self.name();
        if name.chars().nth(100).is_some() {
            format!("{}...", name.chars().take(97).collect::<String>())
        } else {
            name.into_owned()
        }
    }

    // Search the full display name, never the tracker URL or its parameters.
    pub(crate) fn name(&self) -> Cow<'_, str> {
        if let Some((first, _)) = self.plan.as_ref().and_then(|p| p.files.first())
            && let Some(root) = first.split('/').next().filter(|name| !name.is_empty())
        {
            return Cow::Borrowed(root);
        }
        if let Some(id) = hash(&self.link) {
            let name = self
                .link
                .trim_start_matches("magnet:?")
                .split('&')
                .find_map(|s| s.strip_prefix("dn="))
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            // Decode form spaces before percent escapes so %2B stays a plus.
            if name.contains('+') {
                return Cow::Owned(
                    percent_encoding::percent_decode_str(&name.replace('+', " "))
                        .decode_utf8_lossy()
                        .into_owned(),
                );
            }
            return percent_encoding::percent_decode_str(name).decode_utf8_lossy();
        }
        if Path::new(&self.link).is_absolute() {
            return Cow::Borrowed(self.link.rsplit('/').next().unwrap_or_default());
        }
        let label = self
            .link
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .rsplit('/')
            .next()
            .unwrap_or_default();
        percent_encoding::percent_decode_str(label).decode_utf8_lossy()
    }

    pub(crate) fn finish_disk_task(&mut self, task: DiskTask) {
        if let DiskTask::Inspect(handle) = task {
            match handle
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("Recheck interrupted")))
            {
                Ok(report) => {
                    self.stats.size = stats::size(report.total);
                    self.stats.pct = 100. * report.valid as f32 / report.total.max(1) as f32;
                    self.detail = if report.valid == report.total {
                        "Recheck finished. All selected files verified.".into()
                    } else {
                        self.stats.seed = false;
                        if matches!(self.status.as_str(), "Done" | "Already downloaded") {
                            self.status = "File conflict".into();
                            self.reseed = false;
                        }
                        format!(
                            "Recheck found missing or damaged pieces. {} of {} verified.",
                            stats::size(report.valid),
                            stats::size(report.total)
                        )
                    };
                }
                Err(e) => self.detail = format!("Recheck failed. {e}"),
            }
            return;
        }
        if let DiskTask::Check(handle) = task {
            match handle
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("Verification interrupted")))
            {
                Ok(bytes) => {
                    self.stats.size = stats::size(bytes);
                    self.stats.pct = 100.;
                    self.temp.clear();
                    self.reseed = self.seed != "Off";
                    self.status = if self.reseed {
                        "Queued"
                    } else {
                        "Already downloaded"
                    }
                    .into();
                    self.detail = "Existing files verified".into();
                }
                Err(e) => {
                    self.status = "File conflict".into();
                    self.detail = e.to_string();
                }
            }
            return;
        }
        let DiskTask::Move(handle) = task else {
            unreachable!()
        };
        match handle
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("Move worker stopped")))
        {
            Ok(n) => {
                if n > 0 && self.plan.as_ref().is_none_or(|p| p.skipped.is_empty()) {
                    self.stats.size = stats::size(n)
                }
                self.stage = None;
                self.temp.clear();
                self.reseed = self.seed != "Off";
                self.stats.seed = false;
                self.status = if self.reseed { "Queued" } else { "Done" }.into();
                self.detail.clear();
            }
            Err(e) => {
                self.status = "Move failed".into();
                self.detail = format!("{e} - data in {}", self.stage.as_ref().unwrap().display());
            }
        }
    }

    pub(crate) fn begin_move(&mut self) {
        let stage = self.stage.clone().unwrap();
        let dest = self.dir.clone();
        self.status = "Moving".into();
        self.disk_task = Some(DiskTask::Move(std::thread::spawn(move || {
            storage::finish(&stage, Path::new(&dest))
        })));
    }
    pub(crate) fn prepare(&mut self) -> std::io::Result<bool> {
        if let Some(stage) = &self.stage {
            if !stage.is_dir() {
                return Err(std::io::Error::other(
                    "Temporary folder missing. Reconnect the drive and retry.",
                ));
            }
            return Ok(true);
        }
        if self.reseed {
            return Ok(true);
        }
        let Some(plan) = &self.plan else {
            return Ok(true);
        };
        if plan.files.is_empty() && !self.all_files {
            return Ok(true);
        }
        let dest = std::path::PathBuf::from(&self.dir);
        if !plan.files.is_empty() && verify::existing(plan, &dest)? {
            let plan = plan.clone();
            self.status = "Checking files".into();
            self.disk_task = Some(DiskTask::Check(
                std::thread::Builder::new().spawn(move || verify::check(plan, dest))?,
            ));
            return Ok(false);
        }
        // Use an isolated working directory even on the same disk. Only the
        // no-clobber move may publish a new payload to the destination.
        let parent = if self.temp.is_empty() {
            &self.dir
        } else {
            &self.temp
        };
        std::fs::create_dir_all(parent)?;
        self.stage = Some(
            tempfile::Builder::new()
                .prefix(".tide-")
                .tempdir_in(parent)?
                .keep(),
        );
        Ok(true)
    }
    pub(crate) fn start(
        &mut self,
        backend: &mut crate::engine::Backend,
        settings: Settings,
        notify: Option<Notifier>,
    ) -> std::io::Result<Transfer> {
        storage::folders(&self.dir, &self.temp)?;
        if !self.temp.is_empty()
            && self.stage.is_none()
            && std::fs::canonicalize(&self.temp)? != std::fs::canonicalize(&self.dir)?
        {
            self.stage = Some(
                tempfile::Builder::new()
                    .prefix("tide-")
                    .tempdir_in(&self.temp)?
                    .keep(),
            );
        }
        let dir = self
            .stage
            .as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or(&self.dir);
        let seed = if self.stage.is_some() {
            "Off"
        } else {
            self.seed.as_str()
        };
        if let Some(plan) = &self.plan {
            let path = plan
                .metadata
                .to_str()
                .ok_or_else(|| std::io::Error::other("Invalid metadata path"))?;
            return backend.start(path, dir, seed, Some(plan), settings, notify);
        }
        let mut link = self.link.clone();
        if self.reseed && link.starts_with("magnet:") {
            for part in link[8..].split('&') {
                if let Some(hash) = part.strip_prefix("xt=urn:btih:")
                    && hash.len() == 40
                    && hash.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    let file =
                        Path::new(dir).join(format!("{}.torrent", hash.to_ascii_lowercase()));
                    if file.is_file() {
                        link = file.to_string_lossy().into_owned();
                        break;
                    }
                }
            }
        }
        backend.start(&link, dir, seed, None, settings, notify)
    }
}
