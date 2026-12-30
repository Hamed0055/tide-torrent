use crate::{Msg, stats::size};
use iced::{
    Element, Fill,
    widget::{button, checkbox, column, container, row, scrollable, space, text, text_input},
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

const PAGE: usize = 100;

#[derive(Clone, Debug)]
pub enum Action {
    Search(String),
    Largest(bool),
    Page(usize),
    OnlyMatches,
}

pub struct Picker {
    query: String,
    largest: bool,
    page: usize,
    // Indices into entries, which always retains the torrent's file order.
    visible: Vec<usize>,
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
    fn empty(index: usize) -> io::Result<Self> {
        Ok(Self {
            index,
            scratch: tempfile::tempdir()?,
            child: None,
            metadata: None,
            entries: vec![],
            query: String::new(),
            largest: false,
            page: 0,
            visible: vec![],
        })
    }
    pub fn new(index: usize, link: &str, settings: crate::settings::Settings) -> io::Result<Self> {
        let mut picker = Self::empty(index)?;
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
        self.rebuild();
        Ok(())
    }
    fn rebuild(&mut self) {
        self.page = 0;
        let query = self.query.trim().to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| query.is_empty() || e.path.to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect();
        if self.largest {
            self.visible
                .sort_by_key(|&i| std::cmp::Reverse(self.entries[i].bytes));
        }
    }
    pub fn change(&mut self, action: Action) {
        match action {
            Action::Search(query) => self.query = query,
            Action::Largest(enabled) => self.largest = enabled,
            Action::Page(page) => {
                self.page = page.min(self.visible.len().saturating_sub(1) / PAGE);
                return;
            }
            Action::OnlyMatches => {
                if !self.visible.is_empty() {
                    for e in &mut self.entries {
                        e.checked = false;
                    }
                    self.toggle(None, true);
                }
                return;
            }
        }
        self.rebuild();
    }
    pub fn toggle(&mut self, item: Option<usize>, checked: bool) {
        if let Some(i) = item {
            if let Some(e) = self.entries.get_mut(i) {
                e.checked = checked;
            }
        } else {
            for &i in &self.visible {
                self.entries[i].checked = checked;
            }
        }
    }
    pub fn confirm(&self, folder: &Path) -> io::Result<Plan> {
        if self.loading() {
            return Err(io::Error::other("Still fetching metadata"));
        }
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
        .spacing(8);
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
            use crate::view::{panel, primary, secondary};
            let filtered = !self.query.trim().is_empty();
            let (count, bytes) = self
                .entries
                .iter()
                .filter(|e| e.checked)
                .fold((0, 0u64), |(n, bytes), e| {
                    (n + 1, bytes.saturating_add(e.bytes))
                });
            let checked = self
                .visible
                .iter()
                .filter(|&&i| self.entries[i].checked)
                .count();
            let mut search = row![
                text_input("Find files or folders", &self.query)
                    .id("file-search")
                    .size(15)
                    .on_input(|s| Msg::Files(Action::Search(s)))
            ]
            .spacing(8)
            .align_y(iced::Center);
            if !self.query.is_empty() {
                search = search.push(
                    button(text("Reset").size(14))
                        .style(secondary)
                        .on_press(Msg::Files(Action::Search(String::new()))),
                );
            }
            search = search.push(
                checkbox(self.largest)
                    .label("Largest first")
                    .text_size(14)
                    .on_toggle(|v| Msg::Files(Action::Largest(v))),
            );
            let mut tools = row![
                button(
                    text(if filtered {
                        "Select matches"
                    } else {
                        "Select all"
                    })
                    .size(14)
                )
                .style(secondary)
                .on_press_maybe(
                    (checked < self.visible.len()).then_some(Msg::SelectFile(None, true))
                ),
                button(text(if filtered { "Clear matches" } else { "Clear" }).size(14))
                    .style(secondary)
                    .on_press_maybe((checked > 0).then_some(Msg::SelectFile(None, false)))
            ]
            .spacing(6)
            .align_y(iced::Center);
            if filtered {
                tools = tools.push(
                    button(text("Only matches").size(14))
                        .style(secondary)
                        .on_press_maybe(
                            (!self.visible.is_empty()).then_some(Msg::Files(Action::OnlyMatches)),
                        ),
                );
            }
            body = body.push(search).push(tools.wrap());
            let mut list = column![].spacing(8);
            for &i in self.visible.iter().skip(self.page * PAGE).take(PAGE) {
                let e = &self.entries[i];
                list = list.push(
                    row![
                        checkbox(e.checked)
                            .label(&e.path)
                            .text_size(15)
                            .text_shaping(text::Shaping::Advanced)
                            .text_wrapping(text::Wrapping::WordOrGlyph)
                            .width(Fill)
                            .on_toggle(move |v| Msg::SelectFile(Some(i), v)),
                        text(size(e.bytes)).size(14)
                    ]
                    .spacing(10),
                );
            }
            if self.visible.is_empty() {
                list = list.push(text("No matching files. Your selection is unchanged.").size(14));
            }
            body = body.push(
                container(
                    scrollable(list.padding([8, 14]).width(Fill))
                        .id("file-list")
                        .height(Fill),
                )
                .style(panel),
            );
            let pages = self.visible.len().div_ceil(PAGE);
            if pages > 1 {
                body = body.push(
                    row![
                        button(text("Previous").size(14))
                            .style(secondary)
                            .on_press_maybe(
                                self.page
                                    .checked_sub(1)
                                    .map(|p| Msg::Files(Action::Page(p)))
                            ),
                        space::horizontal(),
                        text(format!("Page {} of {pages}", self.page + 1)).size(14),
                        space::horizontal(),
                        button(text("Next").size(14))
                            .style(secondary)
                            .on_press_maybe(
                                (self.page + 1 < pages)
                                    .then_some(Msg::Files(Action::Page(self.page + 1)))
                            )
                    ]
                    .align_y(iced::Center),
                );
            }
            actions = actions
                .push(
                    text(format!(
                        "{count}/{} selected  {}",
                        self.entries.len(),
                        size(bytes)
                    ))
                    .size(14),
                )
                .push(space::horizontal())
                .push(
                    button("Download")
                        .style(primary)
                        .on_press_maybe((count > 0).then_some(Msg::Download)),
                );
        }
        if !error.is_empty() {
            body = body.push(text(error).style(text::danger));
        }
        container(body.push(actions.align_y(iced::Center)))
            .padding(12)
            .into()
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
        let mut p = Picker::empty(0).unwrap();
        p.metadata = Some(file);
        p.entries = (1..=3)
            .map(|i| Entry {
                path: i.to_string(),
                bytes: 1,
                checked: true,
            })
            .collect();
        p.rebuild();
        p.toggle(None, false);
        assert!(p.confirm(root.path()).is_err());
        p.toggle(Some(1), true);
        let plan = p.confirm(root.path()).unwrap();
        let restored: Plan = serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
        assert_eq!(restored.indices, "2");
        assert_eq!(restored.skipped, [1, 3]);
        assert_eq!(fs::read(restored.metadata).unwrap(), b"test fixture");
    }

    #[test]
    fn sorting_and_filtered_actions_keep_original_file_numbers() {
        let mut p = Picker::empty(0).unwrap();
        p.entries = (1..=205)
            .map(|i| Entry {
                path: format!("Bundle/part-{i}.{}", if i % 2 == 0 { "zip" } else { "txt" }),
                bytes: i,
                checked: true,
            })
            .collect();
        p.change(Action::Search(".ZIP".into()));
        p.change(Action::Largest(true));
        assert_eq!(p.visible.len(), 102);
        assert_eq!(p.visible[0], 203);
        p.change(Action::Page(1));
        p.toggle(None, false);
        assert!(p.entries[0].checked && !p.entries[1].checked);
        p.change(Action::OnlyMatches);
        assert_eq!(p.entries.iter().filter(|e| e.checked).count(), 102);
        p.change(Action::Search("part-20.".into()));
        assert_eq!(p.page, 0);
        p.change(Action::OnlyMatches);
        assert_eq!(ranges(&p.entries), "20");
        p.change(Action::Search("does not exist".into()));
        p.change(Action::OnlyMatches);
        assert_eq!(ranges(&p.entries), "20");
    }
}
