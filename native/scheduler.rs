//! Admit work in queue order while keeping manual pauses separate from slot waits.
use crate::{
    App, Job, picker, queue,
    settings::{Limits, MAX_ACTIVE},
};
use std::collections::HashSet;

#[derive(Default)]
struct Slots {
    downloads: usize,
    seeds: usize,
}

impl Slots {
    fn available(&self, limits: Limits, seed: bool) -> bool {
        let total = self.downloads + self.seeds;
        let (used, cap) = if seed {
            (self.seeds, limits.seeds)
        } else {
            (self.downloads, limits.downloads)
        };
        total < MAX_ACTIVE
            && (limits.total == 0 || total < limits.total)
            && (cap == 0 || used < cap)
    }

    fn take(&mut self, seed: bool) {
        if seed {
            self.seeds += 1;
        } else {
            self.downloads += 1;
        }
    }
}

impl Job {
    pub fn seed_slot(&self) -> bool {
        // A recheck can turn a seed into a download. Keep using the final
        // directory for repairs, but account for the actual transfer direction.
        let incomplete = self.stats.total != 0 && !self.stats.checking && self.stats.pct < 100.;
        self.stage.is_none()
            && self.seed != "Off"
            && (self.stats.seed || self.reseed && !incomplete)
    }
}

impl App {
    // Each submission owns a chooser. A multiline paste advances through
    // that window one torrent at a time instead of opening a window per line.
    fn schedule_metadata(&mut self) -> bool {
        let mut batches = HashSet::new();
        let mut active = 0;
        let mut changed = false;
        for job in self.jobs.iter_mut().filter(|j| j.fetching()) {
            if active < self.settings.queue.lookups {
                active += 1;
            } else {
                // A reduced limit releases later lookups, retaining their queue order.
                job.fetch = None;
                if job.status == "Fetching metadata" {
                    job.status = "Queued".into();
                    changed = true;
                }
            }
        }
        for job in &mut self.jobs {
            let interactive = job.status == "Choose files";
            if interactive {
                if !batches.insert(job.batch) {
                    continue;
                }
            } else if job.status != "Queued"
                || !job.all_files
                || job.plan.is_some()
                || active >= self.settings.queue.lookups
            {
                continue;
            }
            let picker = job.fetch.get_or_insert_with(picker::Picker::empty);
            if !picker.waiting() || active >= self.settings.queue.lookups {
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

    pub fn schedule(&mut self) -> bool {
        let mut changed = self.schedule_metadata();
        let mut slots = Slots {
            // Never interrupt verification or a move when the limit decreases.
            downloads: self
                .jobs
                .iter()
                .filter(|j| {
                    matches!(
                        j.disk_task,
                        Some(crate::job::DiskTask::Check(_) | crate::job::DiskTask::Move(_))
                    )
                })
                .count(),
            seeds: 0,
        };
        let limits = self.settings.queue;
        // Reserve download slots before seeds so an unlimited seed cannot
        // permanently block a download under a combined limit.
        for seed in [false, true] {
            for job in &mut self.jobs {
                if job.seed_slot() != seed {
                    continue;
                }
                let Some(t) = &mut job.run else {
                    continue;
                };
                if t.paused {
                    continue;
                }
                if !t.stopping && !slots.available(limits, seed) {
                    match t.pause() {
                        Ok(()) => {
                            // The scheduler can resume Queued jobs. A manual
                            // pause instead persists as Paused until user input.
                            job.status = "Queued".into();
                            changed = true;
                            continue;
                        }
                        Err(e) => job.detail = e.to_string(),
                    }
                }
                slots.take(seed);
            }
            for job in &mut self.jobs {
                if !slots.available(limits, seed) {
                    break;
                }
                if job.status != "Queued"
                    || job.disk_task.is_some()
                    || job.seed_slot() != seed
                    || (job.all_files && job.plan.is_none())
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
                            slots.take(seed);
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
                        slots.take(false);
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
                        slots.take(seed);
                    }
                    Err(e) => {
                        job.status = "Failed".into();
                        job.detail = e.to_string();
                    }
                }
            }
        }
        changed
    }
}
