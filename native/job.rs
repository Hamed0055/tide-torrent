//! Preparation, staging and backend lifecycle of a single torrent.
use crate::{
    Job, Notifier, Settings,
    engine::{Transfer, hash},
    stats, storage, verify,
};
use std::{borrow::Cow, path::Path};
impl Job {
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

    pub(crate) fn finish_disk_task(
        &mut self,
        handle: std::thread::JoinHandle<std::io::Result<u64>>,
    ) {
        if self.status == "Checking files" {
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
        self.disk_task = Some(std::thread::spawn(move || {
            storage::finish(&stage, Path::new(&dest))
        }));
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
            self.disk_task =
                Some(std::thread::Builder::new().spawn(move || verify::check(plan, dest))?);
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
