use crate::{Msg, stats::size};
use iced::{
    Element, Fill,
    widget::{button, checkbox, column, container, row, scrollable, space, text},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};
use tempfile::TempDir;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub files: Vec<(String, u64)>,
    pub metadata: PathBuf,
    pub indices: String,
    pub skipped: Vec<usize>,
}

struct Entry {
    path: String,
    bytes: u64,
    checked: bool,
}

pub struct Picker {
    pub index: usize,
    scratch: TempDir,
    child: Option<Child>,
    metadata: Option<PathBuf>,
    entries: Vec<Entry>,
}

impl Drop for Picker {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn aria() -> Command {
    let mut cmd = Command::new("aria2c");
    cmd.env("LC_ALL", "C")
        .args(["--no-conf", "--enable-color=false"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    cmd
}
impl Picker {
    pub fn new(index: usize, link: &str, settings: crate::settings::Settings) -> io::Result<Self> {
        let scratch = tempfile::tempdir()?;
        let mut picker = Self {
            index,
            scratch,
            child: None,
            metadata: None,
            entries: vec![],
        };
        if Path::new(link).is_absolute() {
            let copy = picker.scratch.path().join("input.torrent");
            fs::copy(link, &copy)?;
            picker.inspect(copy)?;
        } else {
            let mut cmd = aria();
            settings.configure(&mut cmd);
            if link.starts_with("magnet:") {
                cmd.args(["--bt-metadata-only=true", "--bt-save-metadata=true"]);
            } else {
                cmd.args([
                    "--follow-torrent=false",
                    "--follow-metalink=false",
                    "--out=input.torrent",
                    "--max-tries=2",
                ]);
            }
            picker.child = Some(
                cmd.current_dir(picker.scratch.path())
                    .arg("--")
                    .arg(link)
                    .stdout(Stdio::null())
                    .spawn()?,
            );
        }
        Ok(picker)
    }
    fn inspect(&mut self, path: PathBuf) -> io::Result<()> {
        let out = fs::File::create(self.scratch.path().join("listing"))?;
        self.child = Some(
            aria()
                .args(["--show-files", "--"])
                .arg(&path)
                .stdout(out)
                .spawn()?,
        );
        self.metadata = Some(path);
        Ok(())
    }
    pub fn loading(&self) -> bool {
        self.child.is_some()
    }
    // The all-files path keeps the existing peer connection but never waits
    // for --show-files. With metadata in hand, Drop stops any listing child.
    pub fn poll_all(&mut self, folder: &Path) -> io::Result<Option<Plan>> {
        if self.metadata.is_none() {
            if !self.finished()? {
                return Ok(None);
            }
            self.metadata = Some(self.received()?);
        }
        Ok(Some(Plan {
            metadata: self.cache(folder)?,
            files: vec![],
            indices: String::new(),
            skipped: vec![],
        }))
    }
    fn finished(&mut self) -> io::Result<bool> {
        let Some(child) = &mut self.child else {
            return Ok(false);
        };
        let Some(status) = child.try_wait()? else {
            return Ok(false);
        };
        self.child = None;
        if !status.success() {
            return Err(io::Error::other(if self.metadata.is_some() {
                "Invalid torrent"
            } else {
                "Could not fetch torrent metadata. Check the link and retry."
            }));
        }
        Ok(true)
    }
    fn received(&self) -> io::Result<PathBuf> {
        fs::read_dir(self.scratch.path())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "torrent"))
            .ok_or_else(|| io::Error::other("No torrent metadata received"))
    }
    pub fn poll(&mut self) -> io::Result<()> {
        if !self.finished()? {
            return Ok(());
        }
        if self.metadata.is_none() {
            return self.inspect(self.received()?);
        }
        let data = fs::read(self.scratch.path().join("listing"))?;
        self.entries = parse(&String::from_utf8_lossy(&data))
            .ok_or_else(|| io::Error::other("Invalid torrent"))?;
        Ok(())
    }
    pub fn toggle(&mut self, item: Option<usize>, checked: bool) {
        for (i, e) in self.entries.iter_mut().enumerate() {
            if item.is_none_or(|n| n == i) {
                e.checked = checked
            }
        }
    }
    pub fn confirm(&self, folder: &Path) -> io::Result<Plan> {
        let indices = ranges(&self.entries);
        if indices.is_empty() {
            return Err(io::Error::other("Select at least one file"));
        }
        let metadata = self.cache(folder)?;
        let skipped = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| (!e.checked).then_some(i + 1))
            .collect();
        Ok(Plan {
            files: self
                .entries
                .iter()
                .map(|e| (e.path.clone(), e.bytes))
                .collect(),
            metadata,
            indices,
            skipped,
        })
    }
    fn cache(&self, folder: &Path) -> io::Result<PathBuf> {
        let source = self.metadata.as_ref().unwrap();
        fs::create_dir_all(folder)?;
        let mut dest = tempfile::Builder::new()
            .suffix(".torrent")
            .tempfile_in(folder)?;
        io::copy(&mut fs::File::open(source)?, &mut dest)?;
        let (_, metadata) = dest.keep()?;
        Ok(metadata)
    }
    pub fn view<'a>(&'a self, name: String, error: &'a str) -> Element<'a, Msg> {
        let mut body = column![
            crate::view::heading("Choose files", 22),
            text(name)
                .size(15)
                .shaping(text::Shaping::Advanced)
                .wrapping(text::Wrapping::WordOrGlyph)
        ]
        .spacing(14);
        let mut actions = row![
            button("Cancel")
                .style(crate::view::secondary)
                .on_press(Msg::CancelFiles),
            space::horizontal()
        ]
        .spacing(10);
        if self.loading() {
            actions = actions.push(
                button("Download all")
                    .style(crate::view::primary)
                    .on_press(Msg::DownloadAll),
            );
            body = body
                .push(text("Fetching torrent metadata...")).push(text("Download all skips file selection. Tide will wait for metadata in the background.").size(14))
                .push(space::vertical());
        } else {
            let mut list = column![].spacing(8);
            let mut count = 0;
            let mut bytes = 0u64;
            for (i, e) in self.entries.iter().enumerate() {
                if e.checked {
                    count += 1;
                    bytes = bytes.saturating_add(e.bytes)
                }
                list = list.push(
                    row![
                        checkbox(e.checked)
                            .label(&e.path)
                            .text_shaping(text::Shaping::Advanced)
                            .width(Fill)
                            .on_toggle(move |v| Msg::SelectFile(Some(i), v)),
                        text(size(e.bytes)).size(14)
                    ]
                    .spacing(10),
                );
            }
            body = body
                .push(
                    row![
                        button("Select all")
                            .style(crate::view::secondary)
                            .on_press_maybe(
                                (count < self.entries.len()).then_some(Msg::SelectFile(None, true))
                            ),
                        button("Clear")
                            .style(crate::view::secondary)
                            .on_press_maybe((count > 0).then_some(Msg::SelectFile(None, false))),
                        space::horizontal(),
                        text(format!(
                            "{count}/{} selected  {}",
                            self.entries.len(),
                            size(bytes)
                        ))
                    ]
                    .spacing(10)
                    .align_y(iced::Center),
                )
                .push(
                    container(scrollable(list.padding(10)).height(Fill)).style(crate::view::panel),
                );
            actions = actions.push(
                button("Download")
                    .style(crate::view::primary)
                    .on_press_maybe((count > 0).then_some(Msg::Download)),
            );
        }
        if !error.is_empty() {
            body = body.push(text(error).style(text::danger));
        }
        container(body.push(actions)).padding(14).into()
    }
}

// aria2 prints one-based file IDs and exact byte counts under the human-readable sizes.
fn parse(s: &str) -> Option<Vec<Entry>> {
    let (_, table) = s.rsplit_once("idx|path/length\n")?;
    let mut lines = table.lines().skip(1);
    let mut entries = vec![];
    while let Some(line) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        let (id, path) = line.split_once('|')?;
        if id.trim().parse::<usize>().ok()? != entries.len() + 1 {
            return None;
        }
        let bytes = lines
            .next()?
            .rsplit_once('(')?
            .1
            .strip_suffix(')')?
            .replace(',', "")
            .parse()
            .ok()?;
        if !lines.next()?.starts_with("---+") {
            return None;
        }
        entries.push(Entry {
            path: path.trim_start_matches("./").into(),
            bytes,
            checked: true,
        });
    }
    (!entries.is_empty()).then_some(entries)
}
fn ranges(entries: &[Entry]) -> String {
    let mut result = vec![];
    let mut i = 0;
    while i < entries.len() {
        i += 1;
        if !entries[i - 1].checked {
            continue;
        }
        let start = i;
        while i < entries.len() && entries[i].checked {
            i += 1
        }
        result.push(if start == i {
            start.to_string()
        } else {
            format!("{start}-{i}")
        });
    }
    result.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_and_select() {
        let data = "Files:\nidx|path/length\n===+=====\n  1|./top/a file\n   |1KiB (1,024)\n---+-----\n  2|./top/sub/b\n   |2B (2)\n---+-----\n  3|./top/c\n   |3B (3)\n---+-----\n";
        let mut entries = parse(data).unwrap();
        assert_eq!(entries[0].bytes, 1024);
        assert_eq!(entries[0].path, "top/a file");
        assert_eq!(ranges(&entries), "1-3");
        entries[1].checked = false;
        assert_eq!(ranges(&entries), "1,3");
        assert!(parse(&data.replace("2|", "4|")).is_none());
    }
    #[test]
    fn empty_selection_and_persisted_subset() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("input.torrent");
        fs::write(&file, b"test fixture").unwrap();
        let mut p = Picker {
            index: 0,
            scratch: tempfile::tempdir().unwrap(),
            child: None,
            metadata: Some(file),
            entries: (1..=3)
                .map(|i| Entry {
                    path: i.to_string(),
                    bytes: 1,
                    checked: true,
                })
                .collect(),
        };
        p.toggle(None, false);
        assert!(p.confirm(root.path()).is_err());
        p.toggle(Some(1), true);
        let plan = p.confirm(root.path()).unwrap();
        let restored: Plan = serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
        assert_eq!(restored.indices, "2");
        assert_eq!(restored.skipped, [1, 3]);
        assert_eq!(fs::read(restored.metadata).unwrap(), b"test fixture");
    }
}
