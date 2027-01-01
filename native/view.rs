//! Queue presentation. Disk checks and transfer scheduling belong outside the view.
use crate::engine::magnet_for;
use crate::{App, Msg, Settings, engine::SEEDS, settings::Mode};
use crate::{
    Job,
    list::{FILTERS, PAGE},
    stats::size,
};
use iced::{
    Element, Fill,
    widget::{
        button, column, container, pick_list, row, scrollable, space, text, text_editor, text_input,
    },
};
pub(crate) fn heading<'a>(
    label: impl Into<std::borrow::Cow<'a, str>>,
    size: u32,
) -> iced::widget::Text<'a> {
    text(label.into())
        .shaping(text::Shaping::Advanced)
        .wrapping(text::Wrapping::WordOrGlyph)
        .size(size)
        .font(iced::Font {
            weight: iced::font::Weight::Bold,
            ..crate::ui_font()
        })
}
pub(crate) fn primary(theme: &iced::Theme, status: button::Status) -> button::Style {
    let mut style = button::primary(theme, status);
    let dark = theme.extended_palette().is_dark;
    let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
    if status != button::Status::Disabled {
        style.background = Some(
            match (dark, hover) {
                (false, false) => iced::color!(0x075fbc),
                (false, true) => iced::color!(0x08498e),
                (true, false) => iced::color!(0x80caff),
                (true, true) => iced::color!(0xabe1ff),
            }
            .into(),
        );
        style.text_color = if dark {
            iced::Color::BLACK
        } else {
            iced::Color::WHITE
        };
    }
    style.shadow = Default::default();
    style.border = style.border.rounded(2);
    style
}

pub(crate) fn secondary(theme: &iced::Theme, status: button::Status) -> button::Style {
    let mut style = button::secondary(theme, status);
    let p = theme.extended_palette();
    if status != button::Status::Disabled {
        let pair = if status == button::Status::Active {
            p.background.weak
        } else {
            p.background.strong
        };
        style.background = Some(pair.color.into());
        style.text_color = pair.text;
    }
    style.shadow = Default::default();
    style.border = style
        .border
        .rounded(2)
        .width(1)
        .color(p.background.strong.color);
    style
}

pub(crate) fn panel(theme: &iced::Theme) -> container::Style {
    let p = theme.extended_palette();
    container::Style {
        background: Some(p.background.weakest.color.into()),
        border: iced::Border::default()
            .rounded(2)
            .width(1)
            .color(p.background.strong.color),
        ..Default::default()
    }
}
impl App {
    pub(crate) fn view(&self) -> Element<'_, Msg> {
        if let Some(draft) = self.draft {
            return draft.view(&self.error);
        }
        let query = self.list.query.trim().to_lowercase();
        let mut list = column![].spacing(10);
        let (mut active, mut down, mut up) = (0, 0u64, 0u64);
        let mut can_pause = false;
        let mut can_resume = false;
        let matches: Vec<_> = self
            .jobs
            .iter()
            .enumerate()
            .inspect(|(_, j)| {
                if j.run.as_ref().is_some_and(|t| !t.paused && !t.stopping) {
                    active += 1;
                    down = down.saturating_add(j.stats.rates.0);
                    up = up.saturating_add(j.stats.rates.1);
                }
            })
            .filter(|(_, j)| self.list.matches(j, &query))
            .inspect(|(_, j)| {
                can_pause |= j.can_pause();
                can_resume |= j.status == "Paused" && j.disk_task.is_none();
            })
            .collect();
        let count = matches.len();
        let pages = count.div_ceil(PAGE);
        let page = self.list.page.min(pages.saturating_sub(1));
        for (i, j) in matches.into_iter().skip(page * PAGE).take(PAGE) {
            let status = match j.display_status() {
                "Queued" if j.all_files && j.plan.is_none() => "Waiting for metadata",
                "Queued" if j.seed_slot() => "Queued to seed",
                other => other,
            };
            let complete = matches!(status, "Done" | "Seeding" | "Already downloaded");
            let failed = j.failed();
            let badge = container(text(status).size(14))
                .padding([3, 8])
                .style(if failed {
                    container::danger
                } else if complete {
                    container::success
                } else if status == "Downloading" {
                    container::primary
                } else {
                    container::secondary
                });
            let remove = || {
                iced::widget::tooltip(
                    button("Remove").style(secondary).on_press(Msg::Remove(i)),
                    "Remove from queue and keep files",
                    iced::widget::tooltip::Position::Top,
                )
                .style(panel)
                .gap(4)
            };
            let mut controls = row![
                button(text("Open folder").size(14))
                    .style(button::text)
                    .on_press(Msg::Folder(i)),
                button(text(if j.expanded { "Less" } else { "Details" }).size(14))
                    .style(button::text)
                    .on_press(Msg::Details(i))
            ]
            .spacing(8)
            .align_y(iced::Center);
            if j.disk_task.is_some() {
                // Read-only checks keep the original pause/stop state on disk.
            } else if matches!(j.status.as_str(), "Fetching metadata" | "Queued") {
                controls = controls
                    .push(button("Pause").style(primary).on_press(Msg::Pause(i)))
                    .push(button("Stop").style(secondary).on_press(Msg::Stop(i)));
            } else if let Some(t) = &j.run {
                if !t.stopping {
                    controls = controls.push(
                        button(if t.paused { "Resume" } else { "Pause" })
                            .style(primary)
                            .on_press(Msg::Pause(i)),
                    )
                }
                controls = controls.push(
                    button(if t.stopping { "Force stop" } else { "Stop" })
                        .style(if t.stopping {
                            button::danger
                        } else {
                            secondary
                        })
                        .on_press(Msg::Stop(i)),
                );
            } else if j.status == "Paused" {
                controls = controls
                    .push(button("Resume").style(primary).on_press(Msg::Pause(i)))
                    .push(button("Stop").style(secondary).on_press(Msg::Stop(i)));
            } else if j.status == "Choose files" {
                if j.picker().is_some() {
                    controls = controls.push(
                        button("Show files")
                            .style(primary)
                            .on_press(Msg::ShowFiles(j.batch)),
                    );
                } else {
                    controls = controls.push(remove());
                }
            } else {
                if j.status == "Metadata failed" && !j.all_files {
                    controls = controls.push(
                        button("Download all")
                            .style(primary)
                            .on_press(Msg::RetryAll(i)),
                    );
                }
                if j.status == "Invalid torrent" && magnet_for(&j.link).is_some() {
                    controls =
                        controls.push(button("Use magnet").style(primary).on_press(Msg::Magnet(i)));
                }
                if j.status != "Queued" && j.status != "Already downloaded" {
                    controls = controls.push(
                        button(if j.status == "Done" {
                            "Run again"
                        } else {
                            "Retry"
                        })
                        .style(secondary)
                        .on_press(Msg::Retry(i)),
                    )
                }
                controls = controls.push(remove());
            }
            let progress = if status == "Checking files" && j.stats.checking && j.stats.total > 0 {
                (100. * j.stats.verified as f32 / j.stats.total as f32).min(100.)
            } else {
                j.stats.pct
            };
            let mut card = column![
                row![heading(j.label(), 16).width(Fill), badge]
                    .spacing(8)
                    .align_y(iced::Center),
                iced::widget::progress_bar(0.0..=100., progress)
                    .girth(4)
                    .style(if complete {
                        iced::widget::progress_bar::success
                    } else {
                        iced::widget::progress_bar::primary
                    }),
                text(format!(
                    "{}  Seed {}",
                    j.stats.label(j.run.as_ref().is_some_and(|t| !t.paused)),
                    j.seed
                ))
                .size(14),
            ]
            .spacing(8);
            if !j.detail.is_empty() && !j.detail.starts_with("[#") {
                card = card.push(
                    text(&j.detail)
                        .shaping(text::Shaping::Advanced)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .size(14)
                        .style(if failed { text::danger } else { text::default }),
                );
            }
            if j.expanded {
                card = card.push(details(j));
                if j.can_recheck() {
                    controls = controls.push(
                        button("Force recheck")
                            .style(secondary)
                            .on_press(Msg::Recheck(i)),
                    );
                }
            }
            list = list.push(
                container(card.push(controls.wrap()))
                    .padding(12)
                    .width(Fill)
                    .style(panel),
            );
        }
        let mut body = column![].spacing(12).padding([4, 12]);
        if self.composing {
            let can_add = self.input.lines().any(|l| !l.text.trim().is_empty());
            let form = column![
                row![
                    heading("Add torrents", 18),
                    space::horizontal(),
                    button(text("Collapse").size(14))
                        .style(button::text)
                        .on_press(Msg::Compose(false))
                ]
                .align_y(iced::Center),
                text_editor(&self.input)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .id("links")
                    .key_binding(|key| {
                        if key.modifiers.command()
                            && key.key
                                == iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter)
                        {
                            None
                        } else {
                            text_editor::Binding::from_key_press(key)
                        }
                    })
                    .placeholder("Drop .torrent files or paste links, one per line")
                    .height(52)
                    .on_action(Msg::Edit),
                row![
                    text("Save in").width(94),
                    text_input("Download folder", &self.dir).on_input(Msg::Dir)
                ]
                .align_y(iced::Center),
                row![
                    text("Temporary").width(94),
                    text_input("Optional staging folder", &self.temp).on_input(Msg::Temp)
                ]
                .align_y(iced::Center),
                row![
                    text("Seed").size(14),
                    pick_list(&SEEDS[..], Some(self.seed), Msg::Seed)
                        .text_size(14)
                        .width(116),
                    space::horizontal(),
                    button(text("Download all").size(14))
                        .style(secondary)
                        .padding([7, 8])
                        .on_press_maybe(can_add.then_some(Msg::AddAll)),
                    iced::widget::tooltip(
                        button(text("Choose files").size(14))
                            .style(primary)
                            .padding([7, 8])
                            .on_press_maybe(can_add.then_some(Msg::Add)),
                        "Ctrl+Enter",
                        iced::widget::tooltip::Position::Top
                    )
                    .style(panel)
                ]
                .spacing(6)
                .align_y(iced::Center)
            ]
            .spacing(8);
            body = body.push(container(form).padding(10).style(panel));
        } else {
            body = body.push(
                row![
                    button("+ Add torrents")
                        .style(primary)
                        .on_press(Msg::Compose(true)),
                    text("[Ctrl+N]").size(14),
                ]
                .spacing(12)
                .align_y(iced::Center),
            );
        }
        if active > 0 {
            body = body.push(
                text(format!(
                    "{active} active   Down {}/s   Up {}/s",
                    size(down),
                    size(up)
                ))
                .size(14),
            );
        }
        if !self.error.is_empty() {
            body = body.push(text(&self.error).size(14).style(text::danger));
        }
        let filtered = self.list.filtered();
        let title = if filtered {
            format!("Transfers ({count}/{})", self.jobs.len())
        } else {
            format!("Transfers ({count})")
        };
        let mut header = row![heading(title, 17), space::horizontal()]
            .spacing(6)
            .align_y(iced::Center);
        if !self.jobs.is_empty() {
            let pause = if filtered {
                "Pause matches"
            } else {
                "Pause all"
            };
            let resume = if filtered {
                "Resume matches"
            } else {
                "Resume all"
            };
            header = header
                .push(
                    button(text(pause).size(13))
                        .padding([5, 7])
                        .style(secondary)
                        .on_press_maybe(can_pause.then_some(Msg::PauseMatches(true))),
                )
                .push(
                    button(text(resume).size(13))
                        .padding([5, 7])
                        .style(secondary)
                        .on_press_maybe(can_resume.then_some(Msg::PauseMatches(false))),
                );
        }
        body = body.push(header);
        if self.jobs.is_empty() {
            body = body
                .push(text("No transfers yet. Paste a link or drop a torrent to start.").size(15));
        } else {
            let mut search = row![
                text_input("Search torrents  [Ctrl+F]", &self.list.query)
                    .id("search")
                    .size(15)
                    .on_input(Msg::Search),
                pick_list(
                    FILTERS,
                    Some(self.list.filter.unwrap_or("All")),
                    Msg::Filter
                )
                .text_size(15)
            ]
            .spacing(8)
            .align_y(iced::Center);
            if filtered {
                search = search.push(
                    button(text("Reset").size(14))
                        .style(secondary)
                        .on_press(Msg::ResetList),
                );
            }
            body = body.push(search);
            if count == 0 {
                body = body
                    .push(text("No matching transfers. Reset to see the whole queue.").size(14));
            }
            if pages > 1 {
                body = body.push(pager(page, pages));
            }
            body = body.push(list);
            if pages > 1 {
                body = body.push(pager(page, pages));
            }
        }
        let toolbar = row![
            iced::widget::image(self.logo.clone()).width(28).height(28),
            heading("Tide", 21),
            space::horizontal(),
            iced::widget::tooltip(
                pick_list(
                    [Mode::Max, Mode::Medium, Mode::Lite],
                    Some(self.settings.mode),
                    |mode| Msg::Apply(Settings {
                        mode,
                        ..self.settings
                    })
                ),
                "Bandwidth: Max for speed, Medium for streaming, Lite for gaming",
                iced::widget::tooltip::Position::Bottom
            )
            .style(panel)
            .gap(4),
            iced::widget::tooltip(
                button("Background").style(secondary).on_press_maybe(
                    (self.can_hide && self.jobs.iter().all(|j| j.picker().is_none()))
                        .then_some(Msg::Background)
                ),
                "Keep transfers running in the system tray",
                iced::widget::tooltip::Position::Bottom
            )
            .style(panel)
            .gap(4),
            iced::widget::tooltip(
                button(
                    text("⚙")
                        .shaping(iced::widget::text::Shaping::Advanced)
                        .size(22)
                )
                .style(button::text)
                .on_press(Msg::Settings),
                "Settings (Ctrl+,)",
                iced::widget::tooltip::Position::Bottom
            )
            .style(panel)
            .gap(4)
        ]
        .spacing(8)
        .align_y(iced::Center);
        column![
            container(toolbar).padding([8, 12]),
            scrollable(body).id("queue").height(Fill)
        ]
        .padding(6)
        .into()
    }
}

fn pager(page: usize, pages: usize) -> Element<'static, Msg> {
    row![
        button("Previous")
            .style(secondary)
            .on_press_maybe(page.checked_sub(1).map(Msg::Page)),
        space::horizontal(),
        text(format!("Page {} of {pages}", page + 1)).size(14),
        space::horizontal(),
        button("Next")
            .style(secondary)
            .on_press_maybe((page + 1 < pages).then_some(Msg::Page(page + 1))),
    ]
    .align_y(iced::Center)
    .into()
}

fn details(job: &Job) -> Element<'_, Msg> {
    let mut lines = column![].spacing(4);
    let line = |s: String| {
        text(s)
            .size(14)
            .shaping(text::Shaping::Advanced)
            .wrapping(text::Wrapping::WordOrGlyph)
    };
    if job.name().chars().nth(100).is_some() {
        lines = lines.push(line(format!("Name       {}", job.name())));
    }
    lines = lines.push(line(format!("Save in    {}", job.dir)));
    if let Some(stage) = &job.stage {
        lines = lines.push(line(format!("Working    {}", stage.display())));
    }
    if let Some(plan) = &job.plan {
        if plan.files.is_empty() {
            lines = lines.push(line("Selection  All files".into()));
        } else {
            let (count, bytes) = plan
                .files
                .iter()
                .enumerate()
                .filter(|(i, _)| plan.skipped.binary_search(&(i + 1)).is_err())
                .fold((0, 0u64), |(count, sum), (_, (_, bytes))| {
                    (count + 1, sum.saturating_add(*bytes))
                });
            lines = lines.push(line(format!(
                "Selection  {count} of {} files ({})",
                plan.files.len(),
                size(bytes)
            )));
        }
    }
    if job.run.is_some() {
        let ratio = if job.stats.total == 0 {
            "-".to_owned()
        } else {
            format!("{:.2}", job.stats.uploaded as f64 / job.stats.total as f64)
        };
        lines = lines.push(line(format!(
            "Session    {} uploaded   Ratio {ratio}",
            size(job.stats.uploaded)
        )));
    }
    lines.into()
}
