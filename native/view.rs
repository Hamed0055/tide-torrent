//! Queue presentation. Disk checks and transfer scheduling belong outside the view.
use crate::engine::magnet_for;
use crate::{App, Msg, Settings, engine::SEEDS, settings::Mode};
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
        let mut list = column![].spacing(12);
        for (i, j) in self.jobs.iter().enumerate() {
            let status = match &j.run {
                Some(t) if t.stopping && j.status == "Running" => "Reconnecting",
                Some(t) if t.stopping => "Stopping",
                Some(t) if t.paused => "Paused",
                Some(_) if j.stats.seed => "Seeding",
                Some(_) => "Downloading",
                _ => j.status.as_str(),
            };
            let complete = matches!(status, "Done" | "Seeding" | "Already downloaded");
            let failed = status.contains("failed")
                || status.starts_with("Failed")
                || matches!(
                    status,
                    "File conflict" | "Invalid torrent" | "Move interrupted"
                );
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
                    .on_press(Msg::Folder(i))
            ]
            .spacing(8)
            .align_y(iced::Center);
            if j.fetch.is_some() {
                controls = controls.push(button("Stop").style(secondary).on_press(Msg::Stop(i)));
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
                if !self.picker.as_ref().is_some_and(|p| p.index == i) {
                    controls = controls.push(remove());
                }
            } else if j.disk_task.is_none() {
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
            let mut card = column![
                row![heading(j.label(), 16).width(Fill), badge]
                    .spacing(8)
                    .align_y(iced::Center),
                iced::widget::progress_bar(0.0..=100., j.stats.pct)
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
            if !j.detail.is_empty() && !j.detail.starts_with("[#") && status != "Done" {
                card = card.push(
                    text(&j.detail)
                        .shaping(text::Shaping::Advanced)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .size(14)
                        .style(if failed { text::danger } else { text::default }),
                );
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
                    .height(58)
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
                    text("Seed").width(94),
                    pick_list(&SEEDS[..], Some(self.seed), Msg::Seed),
                    space::horizontal(),
                    iced::widget::tooltip(
                        button("Choose files")
                            .style(primary)
                            .padding([7, 14])
                            .on_press_maybe(
                                self.input
                                    .lines()
                                    .any(|l| !l.text.trim().is_empty())
                                    .then_some(Msg::Add)
                            ),
                        "Ctrl+Enter",
                        iced::widget::tooltip::Position::Top
                    )
                    .style(panel)
                    .gap(4)
                ]
                .align_y(iced::Center)
            ]
            .spacing(10);
            body = body.push(container(form).padding(12).style(panel));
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
        if !self.error.is_empty() {
            body = body.push(text(&self.error).size(14).style(text::danger));
        }
        let active = self
            .jobs
            .iter()
            .filter(|j| j.run.as_ref().is_some_and(|t| !t.paused && !t.stopping))
            .count();
        body = body.push(
            row![
                heading(format!("Transfers ({})", self.jobs.len()), 18),
                space::horizontal(),
                text(format!("{active} active")).size(14)
            ]
            .align_y(iced::Center),
        );
        if self.jobs.is_empty() {
            body = body.push(text("No transfers yet. Choose files to start a download.").size(15));
        } else {
            body = body.push(list);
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
                    (self.can_hide && self.picker.is_none()).then_some(Msg::Background)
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
