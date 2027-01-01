#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Stats {
    pub pct: f32,
    pub size: String,
    down: String,
    up: String,
    peers: String,
    eta: String,
    pub seed: bool,
    #[serde(skip)]
    pub checking: bool,
    #[serde(skip)]
    pub verified: u64,
    #[serde(skip)]
    pub uploaded: u64,
    #[serde(skip)]
    pub rates: (u64, u64),
    #[serde(skip)]
    pub total: u64,
}
pub fn size(bytes: u64) -> String {
    let mut v = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if v < 1024. || unit == "TiB" {
            return format!("{v:.1} {unit}");
        }
        v /= 1024.;
    }
    unreachable!()
}
impl Stats {
    // aria2 omits the total size on seed updates and while reconnecting.
    pub fn update_from(&mut self, source: &Self) {
        self.rates = source.rates;
        self.uploaded = source.uploaded;
        self.total = source.total;
        self.pct = source.pct;
        self.seed = source.seed;
        self.checking = source.checking;
        self.verified = source.verified;
        if !source.size.is_empty() {
            self.size.clone_from(&source.size);
        }
        self.down.clone_from(&source.down);
        self.up.clone_from(&source.up);
        self.peers.clone_from(&source.peers);
        self.eta.clone_from(&source.eta);
    }
    pub fn read_rpc(&mut self, status: &serde_json::Value) {
        let number = |key: &str| {
            status[key]
                .as_str()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or_default()
        };
        let total = number("totalLength");
        let done = number("completedLength");
        self.uploaded = number("uploadLength");
        if total > 0 {
            self.total = total;
        }
        self.verified = number("verifiedLength");
        self.checking = !status["verifiedLength"].is_null()
            || status["verifyIntegrityPending"] == "true"
            || status["verifyIntegrityPending"] == true;
        self.seed = !self.checking && (status["seeder"] == "true" || status["seeder"] == true);
        if total > 0 {
            self.size = size(total);
            self.pct = (100. * done as f64 / total as f64).min(100.) as f32;
        }
        if self.seed {
            self.pct = 100.;
        }
        self.peers = number("connections").to_string();
        let down = number("downloadSpeed");
        self.rates = (down, number("uploadSpeed"));
        self.down = format!("{}/s", size(down));
        self.up = format!("{}/s", size(self.rates.1));
        self.eta.clear();
        if down > 0 && total > done && !self.seed {
            let seconds = (total - done).div_ceil(down);
            self.eta = format!(
                "{}:{:02}:{:02}",
                seconds / 3600,
                (seconds / 60) % 60,
                seconds % 60
            );
        }
    }
    pub fn label(&self, live: bool) -> String {
        fn present(value: &str) -> &str {
            if value.is_empty() { "-" } else { value }
        }
        use std::fmt::Write;
        if live && self.checking {
            return format!(
                "Checked {}   Size {}",
                size(self.verified),
                present(&self.size)
            );
        }
        let mut label = String::with_capacity(96);
        write!(label, "{:.1}%", self.pct).unwrap();
        if !self.size.is_empty() || live && !self.seed {
            write!(label, "  Size {}", present(&self.size)).unwrap();
        }
        if live {
            if !self.seed {
                write!(
                    label,
                    "  Down {}  ETA {}",
                    present(&self.down),
                    present(&self.eta)
                )
                .unwrap();
            }
            write!(
                label,
                "  Up {}  Peers {}",
                present(&self.up),
                present(&self.peers)
            )
            .unwrap();
        }
        label
    }
}
#[test]
fn rpc_progress_and_reconnect() {
    use serde_json::json;
    let mut shown = Stats::default();
    shown.read_rpc(&json!({"completedLength":"1024","totalLength":"4096","connections":"5","downloadSpeed":"1024"}));
    assert_eq!(shown.pct, 25.);
    assert_eq!(shown.eta, "0:00:03");
    assert_eq!(shown.rates, (1024, 0));
    let mut next = Stats::default();
    next.read_rpc(&json!({"seeder":"true","connections":"2","uploadSpeed":"8192"}));
    shown.update_from(&next);
    assert_eq!(shown.size, "4.0 KiB");
    assert_eq!(shown.peers, "2");
    assert!(shown.label(true).contains("8.0 KiB/s"));
    assert!(!shown.label(false).contains("KiB/s"));
    assert!(shown.eta.is_empty());
    assert_eq!(shown.rates, (0, 8192));
}

#[test]
fn preexisting_seed_flag_does_not_hide_pending_verification() {
    let mut s = Stats::default();
    for v in [
        serde_json::json!({"seeder":"true","verifyIntegrityPending":"true"}),
        serde_json::json!({"seeder":"true","verifiedLength":"1024"}),
    ] {
        s.read_rpc(&v);
        assert!(s.checking && !s.seed);
    }
    s.read_rpc(&serde_json::json!({"seeder":"true"}));
    assert!(s.seed && !s.checking);
}
