use crate::Msg;
use iced::{
    Element, Fill,
    widget::{
        button, checkbox, column, container, pick_list, row, scrollable, space, text, text_input,
    },
};
use std::{fs, io, path::Path, process::Command};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    Max,
    Medium,
    Lite,
}
impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub lite_down: u32,
    pub lite_up: u32,
    pub down: u32,
    pub up: u32,
    pub limited: bool,
    pub queue: Limits,
}

// Match the shared daemon's hard ceiling. A zero transfer limit is unlimited.
pub const MAX_ACTIVE: usize = 1000;
const LOOKUPS: [usize; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Limits {
    pub downloads: usize,
    pub seeds: usize,
    pub total: usize,
    pub lookups: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            downloads: 3,
            seeds: 0,
            total: 0,
            lookups: 3,
        }
    }
}
impl Limits {
    fn validate(self) -> io::Result<()> {
        if !LOOKUPS.contains(&self.lookups)
            || [self.downloads, self.seeds, self.total]
                .into_iter()
                .any(|n| n > MAX_ACTIVE)
        {
            return Err(io::Error::other("Invalid queue limits"));
        }
        Ok(())
    }
}

const RATES: [u32; 11] = [16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384];

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Max,
            lite_down: 256,
            lite_up: 32,
            down: 1024,
            up: 128,
            limited: false,
            queue: Limits::default(),
        }
    }
}
impl Settings {
    pub fn read(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(data) => {
                let json: serde_json::Value = serde_json::from_slice(&data)?;
                let legacy_slow = json.get("mode").is_none() && json["slow"] == true;
                let mut settings: Self = serde_json::from_value(json)?;
                if legacy_slow {
                    settings.mode = Mode::Medium;
                }
                if [
                    settings.down,
                    settings.up,
                    settings.lite_down,
                    settings.lite_up,
                ]
                .iter()
                .any(|n| !RATES.contains(n))
                {
                    return Err(io::Error::other("Invalid speed limit"));
                }
                settings.queue.validate()?;
                Ok(settings)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
    pub fn save(self, path: &Path) -> io::Result<()> {
        self.queue.validate()?;
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer(&mut tmp, &self)?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn configure(self, cmd: &mut Command) {
        let discover = !self.limited;
        cmd.arg(format!("--enable-dht={discover}"))
            .arg(format!("--enable-peer-exchange={discover}"))
            .args(["--enable-dht6=false", "--bt-enable-lpd=false"]);
        if let Some((down, up)) = self.limits() {
            cmd.arg(format!("--max-overall-download-limit={down}K"))
                .arg(format!("--max-overall-upload-limit={up}K"));
            if self.mode == Mode::Lite {
                cmd.arg("--bt-max-peers=12");
            }
        }
    }
    pub(crate) fn limits(self) -> Option<(u32, u32)> {
        match self.mode {
            Mode::Max => None,
            Mode::Medium => Some((self.down, self.up)),
            Mode::Lite => Some((self.lite_down, self.lite_up)),
        }
    }
    pub fn connection_changes(self, next: Self) -> bool {
        self.limited != next.limited || self.mode != next.mode || self.limits() != next.limits()
    }
    pub fn view(self, error: &str) -> Element<'_, Msg> {
        use crate::view::{heading, panel, primary, secondary};
        let limit = |label: &'static str, value: usize, set: fn(&mut Limits, usize)| {
            let current = if value == 0 {
                String::new()
            } else {
                value.to_string()
            };
            column![
                text(label).size(14),
                text_input("Unlimited", &current)
                    .size(15)
                    .on_input(move |s| {
                        let mut draft = self;
                        if s.is_empty() {
                            set(&mut draft.queue, 0);
                        } else if let Ok(n) = s.parse::<usize>()
                            && n <= MAX_ACTIVE
                        {
                            set(&mut draft.queue, n);
                        }
                        Msg::Draft(draft)
                    })
            ]
            .width(165)
            .spacing(4)
        };
        let q = self.queue;
        let form=column![
            heading("Settings",24),
            heading("Queue",18),
            row![
                limit("Downloads",q.downloads,|q,n|q.downloads=n),
                limit("Seeding uploads",q.seeds,|q,n|q.seeds=n),
                limit("Total active",q.total,|q,n|q.total=n),
                column![
                    text("Metadata lookups").size(14),
                    pick_list(&LOOKUPS[..],Some(q.lookups),move|lookups|Msg::Draft(Self{
                        queue:Limits{lookups,..q},..self
                    })).text_size(15).width(165),
                ].width(165).spacing(4),
            ].spacing(12).wrap(),
            text("Leave a limit blank for unlimited. Downloads take priority over seeds and can also upload pieces. Metadata lookups use separate slots.").size(14),
            heading("Bandwidth per torrent (KiB/s)",18),
            text("Max is unlimited. Use Medium for streaming or Lite for gaming (12 peers).").size(14),
            row![
                text("Medium").width(68),text("Down"),pick_list(&RATES[..],Some(self.down),move|down|Msg::Draft(Self{down,..self})),
                space::horizontal(),text("Up"),pick_list(&RATES[..],Some(self.up),move|up|Msg::Draft(Self{up,..self}))
            ].spacing(6).align_y(iced::Center),
            row![
                text("Lite").width(68),text("Down"),pick_list(&RATES[..],Some(self.lite_down),move|lite_down|Msg::Draft(Self{lite_down,..self})),
                space::horizontal(),text("Up"),pick_list(&RATES[..],Some(self.lite_up),move|lite_up|Msg::Draft(Self{lite_up,..self}))
            ].spacing(6).align_y(iced::Center),
            heading("Privacy",18),
            checkbox(self.limited).label("Limit peer discovery").on_toggle(move|limited|Msg::Draft(Self{limited,..self})),
            text("Disables DHT and peer exchange. Local discovery is always off. Magnets without trackers may stall. Peers and trackers can still see your IP address.").size(14),
            text("Changing peer discovery reconnects transfers.").size(14),
        ].spacing(12);
        let mut body =
            column![scrollable(container(form.width(Fill)).padding(14).style(panel)).height(Fill)]
                .spacing(12);
        if !error.is_empty() {
            body = body.push(text(error).size(14).style(text::danger));
        }
        container(body.push(row![
                button("Cancel").style(secondary).on_press(Msg::Settings),
                space::horizontal(),
                button("Save settings")
                    .style(primary)
                    .on_press(Msg::Apply(self))
            ]))
        .padding(16)
        .into()
    }
}

#[test]
fn presets_and_discovery() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("settings.json");
    let fast = Settings::read(&file).unwrap();
    let slow = Settings {
        limited: true,
        mode: Mode::Medium,
        ..fast
    };
    slow.save(&file).unwrap();
    let mut cmd = Command::new("aria2c");
    Settings::read(&file).unwrap().configure(&mut cmd);
    let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
    assert!(args.contains(&"--max-overall-download-limit=1024K"));
    assert!(args.contains(&"--max-overall-upload-limit=128K"));
    assert!(args.contains(&"--enable-peer-exchange=false") && args.contains(&"--enable-dht=false"));
    let mut cmd = Command::new("aria2c");
    fast.configure(&mut cmd);
    assert!(
        !cmd.get_args()
            .any(|a| a.to_string_lossy().contains("limit"))
    );
    assert!(!fast.connection_changes(Settings { up: 512, ..fast }));
}

#[test]
fn old_speed_preferences_and_lite() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("settings.json");
    fs::write(&file, r#"{"slow":true,"down":512,"up":64,"limited":true}"#).unwrap();
    let mut settings = Settings::read(&file).unwrap();
    assert_eq!(settings.limits(), Some((512, 64)));
    assert!(settings.limited);
    settings.mode = Mode::Lite;
    let mut cmd = Command::new("aria2c");
    settings.configure(&mut cmd);
    assert!(cmd.get_args().any(|s| s == "--bt-max-peers=12"));
    assert_eq!(settings.limits(), Some((256, 32)));
    settings.mode = Mode::Max;
    assert_eq!(settings.limits(), None);
}

#[test]
fn queue_limits_upgrade_and_validate_before_replacing_the_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    fs::write(&path, r#"{"mode":"Lite","limited":true}"#).unwrap();
    let mut s = Settings::read(&path).unwrap();
    assert_eq!(s.queue, Limits::default());
    s.queue = Limits {
        downloads: 6,
        seeds: 2,
        total: 7,
        lookups: 4,
    };
    s.save(&path).unwrap();
    let saved = Settings::read(&path).unwrap();
    assert_eq!(saved, s);
    s.queue.total = MAX_ACTIVE + 1;
    assert!(s.save(&path).is_err());
    s.queue.total = 0;
    s.queue.lookups = 0;
    assert!(s.save(&path).is_err());
    assert_eq!(Settings::read(&path).unwrap(), saved);
}
