pub const MAX_METADATA: u64 = 46 * 1024 * 1024;
use std::path::Path;
pub const SEEDS: [&str; 4] = ["Ratio 1", "Ratio 2", "Unlimited", "Off"];

pub fn hash(link: &str) -> Option<&str> {
    link.strip_prefix("magnet:?")?
        .split('&')
        .filter_map(|field| field.strip_prefix("xt=urn:btih:"))
        .find(|h| {
            (h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                || (h.len() == 32
                    && h.bytes()
                        .all(|b| b.is_ascii_alphabetic() || (b'2'..=b'7').contains(&b)))
        })
}
pub fn validate(link: &str) -> Result<(), String> {
    if hash(link).is_some() {
        return Ok(());
    }
    if Path::new(link).is_absolute() && link.to_ascii_lowercase().ends_with(".torrent") {
        return Path::new(link)
            .is_file()
            .then_some(())
            .ok_or_else(|| format!("Torrent file not found: {link}"));
    }
    if let Some(url) = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"))
        && let Some((host, path)) = url
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .split_once('/')
        && !host.is_empty()
        && path.to_ascii_lowercase().ends_with(".torrent")
    {
        return Ok(());
    }
    Err("Use a BitTorrent magnet, a local .torrent file or a direct .torrent URL.".into())
}
pub fn magnet_for(link: &str) -> Option<String> {
    let path = Path::new(link.split(['?', '#']).next()?);
    let hash = path.file_stem()?.to_str()?;
    (path.extension()?.eq_ignore_ascii_case("torrent")
        && hash.len() == 40
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| format!("magnet:?xt=urn:btih:{hash}"))
}

use crate::{
    Msg, Notifier, Settings,
    picker::Plan,
    resume::{Cache, Watch},
    rpc::Daemon,
    stats::Stats,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs, io,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

pub enum Outcome {
    Complete,
    Stopped,
    Failed(String),
}
#[derive(Default)]
pub struct Snapshot {
    pub resumed: bool,
    pub rechecked: bool,
    pub stats: Stats,
    pub outcome: Option<Outcome>,
    pub control_error: Option<(bool, String)>,
    pub limits_error: Option<String>,
}
type Shared = Arc<Mutex<Snapshot>>;
pub struct Transfer {
    pub settings: Settings,
    pub snapshot: Shared,
    pub paused: bool,
    pub stopping: bool,
    id: u64,
    tx: mpsc::Sender<Request>,
}

impl Transfer {
    pub fn drained(&self) -> bool {
        self.snapshot.lock().unwrap().outcome.is_some()
    }
    fn send(&self, method: &'static str) -> io::Result<()> {
        self.tx
            .send(Request::Control(self.id, method))
            .map_err(|_| io::Error::other("Backend stopped"))
    }
    pub fn pause(&mut self) -> io::Result<()> {
        self.send(if self.paused { "unpause" } else { "forcePause" })?;
        self.paused = !self.paused;
        Ok(())
    }
    pub fn recheck(&self) -> io::Result<()> {
        self.send("recheck")
    }
    pub fn stop(&mut self) -> io::Result<()> {
        self.send("forceRemove")?;
        self.stopping = true;
        Ok(())
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Visibility {
    #[default]
    Focused,
    Unfocused,
    Tray,
}
impl Visibility {
    fn interval(self, only_seeds: bool) -> Duration {
        Duration::from_secs(match self {
            Self::Focused => 1,
            Self::Tray if only_seeds => 15,
            Self::Unfocused | Self::Tray => 5,
        })
    }
}

enum Request {
    Visibility(Visibility),
    Limits(Settings),
    Add {
        id: u64,
        link: String,
        options: Value,
        settings: Settings,
        snapshot: Shared,
    },
    Control(u64, &'static str),
    Reset,
    Quit,
}
#[derive(Default)]
pub struct Backend {
    pub cache: Cache,
    worker: Option<(mpsc::Sender<Request>, thread::JoinHandle<()>)>,
    visibility: Visibility,
    next: u64,
}
fn bandwidth(settings: Settings) -> Value {
    let (down, up) = settings.limits().unwrap_or_default();
    json!({
        "max-download-limit": (down * 1024).to_string(),
        "max-upload-limit": (up * 1024).to_string(),
        "bt-max-peers": if settings.mode == crate::settings::Mode::Lite { "12" } else { "55" }
    })
}

impl Backend {
    pub fn limits(&self, settings: Settings) -> io::Result<()> {
        if let Some((tx, _)) = &self.worker {
            tx.send(Request::Limits(settings))
                .map_err(|_| io::Error::other("Backend stopped"))?;
        }
        Ok(())
    }
    pub fn visibility(&mut self, visibility: Visibility) {
        if self.visibility != visibility {
            self.visibility = visibility;
            if let Some((tx, _)) = &self.worker {
                let _ = tx.send(Request::Visibility(visibility));
            }
        }
    }
    pub fn reset(&self) {
        if let Some((tx, _)) = &self.worker {
            let _ = tx.send(Request::Reset);
        }
    }
    pub fn shutdown(&mut self) {
        if let Some((tx, handle)) = self.worker.take() {
            let _ = tx.send(Request::Quit);
            let _ = handle.join();
        }
    }
    pub fn start(
        &mut self,
        link: &str,
        dir: &str,
        seed: &str,
        files: Option<&Plan>,
        settings: Settings,
        notify: Option<Notifier>,
    ) -> io::Result<Transfer> {
        let mut options = bandwidth(settings);
        options["dir"] = json!(dir);
        if seed == "Off" {
            options["seed-time"] = json!("0");
        } else {
            options["seed-ratio"] = json!(match seed {
                "Unlimited" => "0",
                "Ratio 2" => "2",
                _ => "1",
            });
        }
        if let Some(p) = files.filter(|p| !p.indices.is_empty()) {
            options["select-file"] = json!(p.indices);
            if !p.skipped.is_empty() {
                let key = p
                    .metadata
                    .file_stem()
                    .ok_or_else(|| io::Error::other("Invalid metadata filename"))?
                    .to_string_lossy();
                options["index-out"] = json!(
                    p.skipped
                        .iter()
                        .map(|i| format!("{i}=.tide-pieces-{key}/{i}"))
                        .collect::<Vec<_>>()
                );
            }
        }
        if self.worker.is_none() {
            let (tx, rx) = mpsc::channel();
            let visibility = self.visibility;
            let cache = std::mem::take(&mut self.cache);
            let handle = thread::Builder::new()
                .name("tide-rpc".into())
                .spawn(move || run(rx, notify, visibility, cache))?;
            self.worker = Some((tx, handle));
        }
        let tx = self.worker.as_ref().unwrap().0.clone();
        self.next += 1;
        let id = self.next;
        let snapshot = Shared::default();
        tx.send(Request::Add {
            id,
            link: link.into(),
            options,
            settings,
            snapshot: snapshot.clone(),
        })
        .map_err(|_| io::Error::other("Backend stopped"))?;
        Ok(Transfer {
            settings,
            snapshot,
            paused: false,
            stopping: false,
            id,
            tx,
        })
    }
}
impl Drop for Backend {
    fn drop(&mut self) {
        self.shutdown()
    }
}
struct Item {
    gid: String,
    snapshot: Shared,
    paused: bool,
    seeding: bool,
    watch: Option<Watch>,
    ready: bool,
    rechecking: bool,
}
fn add(
    d: &Daemon,
    link: &str,
    mut opts: Value,
    cache: &mut Cache,
) -> io::Result<(String, Option<Watch>, bool)> {
    let id = |value: Value| {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("Missing aria2 transfer ID"))
    };
    if !Path::new(link).is_absolute() {
        return Ok((
            id(d.call("addUri", vec![json!([link]), opts])?)?,
            None,
            false,
        ));
    }
    // Base64 plus JSON must fit the private daemon's 64 MiB request limit.
    if fs::metadata(link)?.len() > MAX_METADATA {
        return Err(io::Error::other(
            "Torrent metadata exceeds the 46 MiB RPC limit",
        ));
    }
    let data = fs::read(link)?;
    let dir = std::path::PathBuf::from(opts["dir"].as_str().unwrap_or_default());
    let staged = opts["seed-time"] == "0";
    // Inspect the actual file mapping before letting aria2 open any payload.
    opts["pause"] = json!("true");
    if !staged {
        opts["force-save"] = json!("true");
    }
    let gid = id(d.call(
        "addTorrent",
        vec![json!(STANDARD.encode(&data)), json!([]), opts],
    )?)?;
    let watch = Watch::new(d, &gid, &dir, &data, staged);
    let resumed = watch.as_ref().is_some_and(|w| w.consume(cache))
        && d.call(
            "changeOption",
            vec![json!(gid), json!({"check-integrity":"false"})],
        )
        .is_ok();
    if let Err(e) = d.call("unpause", vec![json!(gid)]) {
        let _ = d.call("forceRemove", vec![json!(gid)]);
        return Err(e);
    }
    Ok((gid, watch, resumed))
}
fn wake(notify: &mut Option<Notifier>) {
    if let Some(tx) = notify {
        let _ = tx.try_send(Msg::Tick);
    }
}
fn poll(
    d: &Daemon,
    jobs: &mut HashMap<u64, Item>,
    notify: &mut Option<Notifier>,
) -> io::Result<()> {
    let keys = json!([
        "gid",
        "status",
        "errorMessage",
        "errorCode",
        "followedBy",
        "seeder",
        "verifiedLength",
        "verifyIntegrityPending",
        "completedLength",
        "totalLength",
        "downloadSpeed",
        "uploadSpeed",
        "uploadLength",
        "connections"
    ]);
    let list = d.call("tellActive", vec![keys.clone()])?;
    let active: HashMap<_, _> = list
        .as_array()
        .ok_or_else(|| io::Error::other("Missing active list"))?
        .iter()
        .filter_map(|v| Some((v["gid"].as_str()?, v)))
        .collect();
    let mut done = vec![];
    for (id, item) in jobs.iter_mut() {
        if item.paused {
            continue;
        }
        let status;
        let v = if let Some(v) = active.get(item.gid.as_str()) {
            *v
        } else {
            match d.call("tellStatus", vec![json!(item.gid), keys.clone()]) {
                Ok(result) => status = result,
                Err(e) if e.kind() == io::ErrorKind::Other => {
                    item.snapshot.lock().unwrap().outcome = Some(Outcome::Failed(e.to_string()));
                    done.push(*id);
                    wake(notify);
                    continue;
                }
                Err(e) => return Err(e),
            }
            &status
        };
        if let Some(next) = v["followedBy"][0].as_str() {
            item.gid = next.into();
            continue;
        }
        item.paused = v["status"] == "paused";
        let mut state = item.snapshot.lock().unwrap();
        let was_seed = state.stats.seed;
        state.stats.read_rpc(v);
        item.seeding = state.stats.seed;
        item.ready = v["status"] == "active" && !state.stats.checking;
        if item.rechecking && item.ready {
            item.rechecking = false;
            state.rechecked = true;
            wake(notify);
        }
        state.outcome = match v["status"].as_str() {
            Some("complete") => Some(Outcome::Complete),
            Some("removed") => Some(Outcome::Stopped),
            Some("error") => Some(Outcome::Failed(
                v["errorMessage"]
                    .as_str()
                    .unwrap_or("aria2 transfer failed")
                    .into(),
            )),
            _ => None,
        };
        if state.outcome.is_some() {
            done.push(*id);
        }
        if state.outcome.is_some() || (!was_seed && state.stats.seed) {
            wake(notify)
        }
    }
    for id in done {
        if let Some(t) = jobs.remove(&id) {
            let _ = d.call("removeDownloadResult", vec![json!(t.gid)]);
        }
    }
    Ok(())
}
fn run(
    rx: mpsc::Receiver<Request>,
    mut notify: Option<Notifier>,
    mut visibility: Visibility,
    mut cache: Cache,
) {
    cache.load();
    let mut daemon: Option<Daemon> = None;
    let mut jobs = HashMap::<u64, Item>::new();
    let mut next = Instant::now();
    loop {
        let request = if jobs.values().all(|t| t.paused) {
            match rx.recv() {
                Ok(r) => Some(r),
                Err(_) => break,
            }
        } else {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(r) => Some(r),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => break,
            }
        };
        match request {
            Some(Request::Quit) => {
                if let Some(mut d) = daemon.take()
                    && poll(&d, &mut jobs, &mut None).is_ok()
                    && d.shutdown()
                {
                    let keys = jobs
                        .values()
                        .filter(|j| j.ready && !j.paused)
                        .filter_map(|j| j.watch.as_ref()?.checkpoint(j.seeding))
                        .collect();
                    let _ = cache.save(keys);
                }
                break;
            }
            Some(Request::Visibility(mode)) => {
                visibility = mode;
                // A restored window must not wait for a long tray interval.
                if mode == Visibility::Focused {
                    next = Instant::now();
                }
            }
            Some(Request::Limits(settings)) => {
                if let Some(d) = &daemon {
                    let options = bandwidth(settings);
                    for item in jobs.values() {
                        if let Err(e) =
                            d.call("changeOption", vec![json!(item.gid), options.clone()])
                        {
                            item.snapshot.lock().unwrap().limits_error = Some(format!(
                                "Speed change failed. Stop and retry this transfer. {e}"
                            ));
                            wake(&mut notify);
                        }
                    }
                }
                next = Instant::now();
            }
            Some(Request::Reset) => {
                jobs.clear();
                daemon = None;
                continue;
            }
            Some(Request::Add {
                id,
                link,
                options,
                settings,
                snapshot,
            }) => {
                let result = (|| {
                    if daemon.is_none() {
                        daemon = Some(Daemon::launch(settings)?)
                    }
                    add(daemon.as_ref().unwrap(), &link, options, &mut cache)
                })();
                match result {
                    Ok((gid, watch, resumed)) => {
                        snapshot.lock().unwrap().resumed = resumed;
                        // Discover newly resumed seeds promptly so they release download slots.
                        next = next.min(Instant::now() + Duration::from_millis(600));
                        jobs.insert(
                            id,
                            Item {
                                gid,
                                snapshot,
                                paused: false,
                                seeding: false,
                                watch,
                                ready: false,
                                rechecking: false,
                            },
                        );
                    }
                    Err(e) => {
                        snapshot.lock().unwrap().outcome = Some(Outcome::Failed(e.to_string()));
                        wake(&mut notify);
                    }
                }
            }
            Some(Request::Control(id, method)) => {
                if let (Some(item), Some(d)) = (jobs.get_mut(&id), daemon.as_ref()) {
                    // The shortcut only applies to this start. A later unpause
                    // may follow arbitrary changes to the files on disk.
                    let control = || {
                        // aria2 restarts only this GID when a reserved option
                        // changes. Its normal integrity pass rebuilds the map.
                        if method == "recheck"
                            || method == "unpause" && item.snapshot.lock().unwrap().resumed
                        {
                            d.call(
                                "changeOption",
                                vec![json!(item.gid), json!({"check-integrity":"true"})],
                            )?;
                            let mut state = item.snapshot.lock().unwrap();
                            state.resumed = false;
                            if method == "recheck" {
                                state.stats.checking = true;
                                state.stats.verified = 0;
                                state.rechecked = false;
                                return Ok(Value::Null);
                            }
                        }
                        d.call(method, vec![json!(item.gid)])
                    };
                    match control() {
                        Ok(_) => {
                            item.paused = method == "forcePause";
                            item.rechecking = method == "recheck";
                        }
                        Err(e) => {
                            let mut state = item.snapshot.lock().unwrap();
                            state.control_error = Some((item.paused, e.to_string()));
                            // Reconcile even a previously paused job if the session disappeared.
                            item.paused = false;
                            wake(&mut notify);
                        }
                    }
                    next = Instant::now();
                    if item.rechecking {
                        next += Duration::from_millis(300);
                    }
                }
            }
            None => {
                if let Err(e) = poll(daemon.as_ref().unwrap(), &mut jobs, &mut notify) {
                    daemon = None;
                    for (_, item) in jobs.drain() {
                        item.snapshot.lock().unwrap().outcome =
                            Some(Outcome::Failed(e.to_string()));
                    }
                    wake(&mut notify);
                }
                let only_seeds = jobs.values().all(|j| j.paused || j.seeding);
                next = Instant::now() + visibility.interval(only_seeds);
            }
        }
        if jobs.is_empty() {
            daemon = None;
        }
    }
}

#[test]
#[ignore = "requires aria2c"]
fn rpc_respects_selected_files_and_pause() {
    use std::time::Duration;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_str().unwrap();
    let meta = root.path().join("input.torrent");
    fs::write(&meta,b"d8:announce26:http://127.0.0.1:1/tracker4:infod5:filesld6:lengthi1e4:pathl1:aeed6:lengthi1e4:pathl1:beed6:lengthi1e4:pathl1:ceee4:name4:test12:piece lengthi16384e6:pieces20:012345678901234567897:privatei1eee").unwrap();
    let d = Daemon::launch(Settings {
        limited: true,
        ..Default::default()
    })
    .unwrap();
    let (gid, _, _) = add(
        &d,
        meta.to_str().unwrap(),
        json!({"dir":dir,"select-file":"2","index-out":["1=.cache/1","3=.cache/3"]}),
        &mut Cache::default(),
    )
    .unwrap();
    thread::sleep(Duration::from_millis(300));
    let files = d.call("getFiles", vec![json!(gid)]).unwrap();
    assert_eq!(files[0]["selected"], "false");
    assert_eq!(files[1]["selected"], "true");
    assert_eq!(files[2]["selected"], "false");
    assert!(
        files[0]["path"].as_str().unwrap().ends_with(".cache/1"),
        "{files}"
    );
    assert!(files[2]["path"].as_str().unwrap().ends_with(".cache/3"));
    for (mode, limit, peers) in [
        (crate::settings::Mode::Lite, "262144", "12"),
        (crate::settings::Mode::Medium, "1048576", "55"),
        (crate::settings::Mode::Max, "0", "55"),
    ] {
        d.call(
            "changeOption",
            vec![
                json!(gid),
                bandwidth(Settings {
                    mode,
                    ..Settings::default()
                }),
            ],
        )
        .unwrap();
        let updated = d.call("getOption", vec![json!(gid)]).unwrap();
        assert_eq!(updated["max-download-limit"], limit);
        assert_eq!(updated["bt-max-peers"], peers);
    }
    d.call("forcePause", vec![json!(gid)]).unwrap();
    for _ in 0..50 {
        let state = d
            .call("tellStatus", vec![json!(gid), json!(["status"])])
            .unwrap();
        if state["status"] == "paused" {
            d.call("unpause", vec![json!(gid)]).unwrap();
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("aria2 did not pause the job");
}
