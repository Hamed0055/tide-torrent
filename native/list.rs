//! Transient queue controls. Always address the original queue, even on filtered pages.
use crate::{App, Job};

pub const PAGE: usize = 20;
pub const FILTERS: [&str; 8] = [
    "All",
    "Downloading",
    "Seeding",
    "Waiting",
    "Paused",
    "Stopped",
    "Finished",
    "Errors",
];

#[derive(Default)]
pub struct List {
    pub query: String,
    pub filter: Option<&'static str>,
    pub page: usize,
}

impl List {
    pub fn filtered(&self) -> bool {
        !self.query.trim().is_empty() || self.filter.is_some()
    }

    pub fn matches(&self, job: &Job, query: &str) -> bool {
        let state = job.display_status();
        let matches = match self.filter {
            None => true,
            Some("Waiting") => matches!(
                state,
                "Queued" | "Choose files" | "Fetching metadata" | "Checking files" | "Moving"
            ),
            Some("Finished") => matches!(state, "Done" | "Already downloaded"),
            Some("Errors") => job.failed(),
            Some(filter) => state == filter,
        };
        matches && (query.is_empty() || job.name().to_lowercase().contains(query))
    }
}

impl Job {
    pub fn display_status(&self) -> &str {
        if matches!(self.disk_task, Some(crate::job::DiskTask::Inspect(_))) {
            return "Checking files";
        }
        match &self.run {
            Some(t) if t.stopping => "Stopping",
            Some(t) if t.paused => &self.status,
            Some(_) if self.stats.checking => "Checking files",
            Some(_) if self.stats.seed => "Seeding",
            Some(_) => "Downloading",
            _ => &self.status,
        }
    }

    pub fn failed(&self) -> bool {
        matches!(
            self.status.as_str(),
            "Failed"
                | "Metadata failed"
                | "Move failed"
                | "Move interrupted"
                | "File conflict"
                | "Invalid torrent"
        )
    }

    pub fn can_pause(&self) -> bool {
        matches!(
            self.status.as_str(),
            "Running" | "Queued" | "Fetching metadata"
        ) && self.disk_task.is_none()
            && self.run.as_ref().is_none_or(|t| !t.stopping)
    }

    pub fn set_paused(&mut self, pause: bool) -> Result<(), String> {
        if self.disk_task.is_some() {
            return Ok(());
        }
        if pause && self.can_pause() {
            if let Some(t) = &mut self.run
                && !t.paused
            {
                t.pause().map_err(|e| e.to_string())?;
            }
            self.fetch = None;
            self.status = "Paused".into();
        } else if !pause && self.status == "Paused" {
            // Unpause through schedule() so Resume all respects the download limit.
            self.status = "Queued".into();
        }
        Ok(())
    }
}

impl App {
    pub fn pause_matches(&mut self, paused: bool) -> Result<(), String> {
        let query = self.list.query.trim().to_lowercase();
        let mut result = Ok(());
        for job in &mut self.jobs {
            if self.list.matches(job, &query)
                && let Err(e) = job.set_paused(paused)
            {
                result = Err(e);
            }
        }
        result
    }
}
