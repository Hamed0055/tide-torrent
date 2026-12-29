use crate::Msg;
use iced::{
    Element, Fill,
    widget::{button, checkbox, column, container, pick_list, row, scrollable, space, text},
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
                Ok(settings)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
    pub fn save(self, path: &Path) -> io::Result<()> {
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
        let form=column![
            crate::view::heading("Settings",24),
            crate::view::heading("Bandwidth per torrent",18),
            text("Max is unlimited. Use Medium for streaming or Lite for gaming (12 peers).").size(15),
            row![
                text("Medium").width(80),text("Down"),pick_list(&RATES[..],Some(self.down),move|down|Msg::Draft(Self{down,..self})),text("KiB/s"),
                space::horizontal(),text("Up"),pick_list(&RATES[..],Some(self.up),move|up|Msg::Draft(Self{up,..self})),text("KiB/s")
            ].spacing(8).align_y(iced::Center),
            row![
                text("Lite").width(80),text("Down"),pick_list(&RATES[..],Some(self.lite_down),move|lite_down|Msg::Draft(Self{lite_down,..self})),text("KiB/s"),
                space::horizontal(),text("Up"),pick_list(&RATES[..],Some(self.lite_up),move|lite_up|Msg::Draft(Self{lite_up,..self})),text("KiB/s")
            ].spacing(8).align_y(iced::Center),
            crate::view::heading("Privacy",18),
            checkbox(self.limited).label("Limit peer discovery").on_toggle(move|limited|Msg::Draft(Self{limited,..self})),
            text("Disables DHT and peer exchange. Local discovery is always off. Magnets without trackers may stall.").size(15),
            text("Peers and trackers can still see your IP address.").size(15),
            text("Changing network settings reconnects active torrents.").size(14),
            text(error).style(text::danger),
            row![button("Cancel").style(crate::view::secondary).on_press(Msg::Settings),space::horizontal(),button("Save settings").style(crate::view::primary).on_press(Msg::Apply(self))],
        ].spacing(15);
        container(scrollable(
            container(form.width(Fill))
                .padding(16)
                .style(crate::view::panel),
        ))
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
