mod loader;
use crate::stats::size;
use iced::{
    Element, Fill,
    widget::{button, checkbox, column, container, row, scrollable, space, text, text_input},
};
pub(crate) use loader::list_local;
use std::{
    io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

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
    Toggle(Option<usize>, bool),
    Cancel,
    Download,
    All,
}

pub struct Picker {
    query: String,
    largest: bool,
    page: usize,
    // Indices into entries, which always retains the torrent's file order.
    visible: Vec<usize>,
    pub id: usize,
    pub error: String,
    loader: Option<loader::Loader>,
    metadata: Option<tempfile::TempPath>,
    entries: Vec<Entry>,
    selected: usize,
    selected_bytes: u64,
    visible_checked: usize,
}

impl Picker {
    pub fn empty() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            error: String::new(),
            loader: None,
            metadata: None,
            entries: vec![],
            query: String::new(),
            largest: false,
            page: 0,
            visible: vec![],
            selected: 0,
            selected_bytes: 0,
            visible_checked: 0,
        }
    }
    pub fn waiting(&self) -> bool {
        self.loader.is_none() && self.loading()
    }
    pub fn loading(&self) -> bool {
        self.metadata.is_none()
    }
    pub fn start(
        &mut self,
        link: String,
        folder: PathBuf,
        settings: crate::Settings,
        notify: Option<crate::Notifier>,
        skip: bool,
    ) -> io::Result<()> {
        self.loader = Some(loader::Loader::start(link, folder, settings, notify, skip)?);
        Ok(())
    }
    pub fn skip(&self) {
        if let Some(loader) = &self.loader {
            loader.skip();
        }
    }
    pub fn poll(&mut self) -> io::Result<()> {
        if let Some(loader) = &self.loader
            && let Some(loaded) = loader.poll()?
        {
            self.metadata = Some(loaded.metadata);
            self.loader = None;
            self.entries = loaded.entries;
            self.rebuild();
        }
        Ok(())
    }
    fn recount(&mut self) {
        (self.selected, self.selected_bytes) = self
            .entries
            .iter()
            .filter(|e| e.checked)
            .fold((0, 0u64), |(n, bytes), e| {
                (n + 1, bytes.saturating_add(e.bytes))
            });
        self.visible_checked = self
            .visible
            .iter()
            .filter(|&&i| self.entries[i].checked)
            .count();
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
        self.recount();
    }
    pub fn change(&mut self, action: Action) {
        self.error.clear();
        match action {
            Action::Toggle(item, checked) => return self.toggle(item, checked),
            Action::Cancel | Action::Download | Action::All => return,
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
        self.recount();
    }
    pub fn confirm(&mut self, all: bool) -> io::Result<Plan> {
        if !all && self.selected == 0 {
            return Err(io::Error::other("Select at least one file"));
        }
        let path = self
            .metadata
            .take()
            .ok_or_else(|| io::Error::other("Still fetching metadata"))?;
        let metadata = path.keep().map_err(|e| {
            self.metadata = Some(e.path);
            e.error
        })?;
        let indices = if all {
            String::new()
        } else {
            ranges(&self.entries)
        };
        let skipped = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| (!all && !e.checked).then_some(i + 1))
            .collect();
        Ok(Plan {
            files: std::mem::take(&mut self.entries)
                .into_iter()
                .map(|e| (e.path, e.bytes))
                .collect(),
            metadata,
            indices,
            skipped,
        })
    }
    pub fn view(&self, name: String) -> Element<'_, Action> {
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
                .on_press(Action::Cancel),
            space::horizontal()
        ]
        .spacing(10);
        if self.loading() {
            actions = actions.push(
                button("Download all")
                    .style(crate::view::primary)
                    .on_press(Action::All),
            );
            body = body
                .push(text(if self.waiting() {"Waiting for a metadata slot..."} else {"Fetching torrent metadata..."})).push(text("Download all skips file selection. Tide will wait for metadata in the background.").size(14))
                .push(space::vertical());
        } else {
            use crate::view::{panel, primary, secondary};
            let filtered = !self.query.trim().is_empty();
            let (count, bytes, checked) =
                (self.selected, self.selected_bytes, self.visible_checked);
            let mut search = row![
                text_input("Find files or folders", &self.query)
                    .id(format!("file-search-{}", self.id))
                    .size(15)
                    .on_input(Action::Search)
            ]
            .spacing(8)
            .align_y(iced::Center);
            if !self.query.is_empty() {
                search = search.push(
                    button(text("Reset").size(14))
                        .style(secondary)
                        .on_press(Action::Search(String::new())),
                );
            }
            search = search.push(
                checkbox(self.largest)
                    .label("Largest first")
                    .text_size(14)
                    .on_toggle(Action::Largest),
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
                    (checked < self.visible.len()).then_some(Action::Toggle(None, true))
                ),
                button(text(if filtered { "Clear matches" } else { "Clear" }).size(14))
                    .style(secondary)
                    .on_press_maybe((checked > 0).then_some(Action::Toggle(None, false)))
            ]
            .spacing(6)
            .align_y(iced::Center);
            if filtered {
                tools = tools.push(
                    button(text("Only matches").size(14))
                        .style(secondary)
                        .on_press_maybe((!self.visible.is_empty()).then_some(Action::OnlyMatches)),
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
                            .on_toggle(move |v| Action::Toggle(Some(i), v)),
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
                        .id(format!("file-list-{}", self.id))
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
                            .on_press_maybe(self.page.checked_sub(1).map(Action::Page)),
                        space::horizontal(),
                        text(format!("Page {} of {pages}", self.page + 1)).size(14),
                        space::horizontal(),
                        button(text("Next").size(14))
                            .style(secondary)
                            .on_press_maybe(
                                (self.page + 1 < pages).then_some(Action::Page(self.page + 1))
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
                        .on_press_maybe((count > 0).then_some(Action::Download)),
                );
        }
        if !self.error.is_empty() {
            body = body.push(text(&self.error).style(text::danger));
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
    use std::fs;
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
        let mut p = Picker::empty();
        p.metadata = Some(tempfile::TempPath::try_from_path(file).unwrap());
        p.entries = (1..=3)
            .map(|i| Entry {
                path: i.to_string(),
                bytes: 1,
                checked: true,
            })
            .collect();
        p.rebuild();
        p.toggle(None, false);
        assert!(p.confirm(false).is_err());
        p.toggle(Some(1), true);
        let plan = p.confirm(false).unwrap();
        let restored: Plan = serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
        assert_eq!(restored.indices, "2");
        assert_eq!(restored.skipped, [1, 3]);
        assert_eq!(fs::read(restored.metadata).unwrap(), b"test fixture");
    }

    #[test]
    fn sorting_and_filtered_actions_keep_original_file_numbers() {
        let mut p = Picker::empty();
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
