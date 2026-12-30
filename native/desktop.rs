use crate::{App, Msg, engine::Visibility};
use iced::keyboard::{Key, key::Named};
use iced::widget::operation;
fn show_form() -> Task<Event> {
    Task::batch([
        operation::snap_to("queue", operation::RelativeOffset::START),
        operation::focus("links"),
    ])
}
use iced::{Element, Size, Subscription, Task, window};

pub struct Desktop {
    app: App,
    main: window::Id,
    hidden: bool,
    focused: bool,
    files: Option<window::Id>,
}

#[derive(Debug, Clone)]
pub enum Event {
    Quit,
    Tab(bool),
    Shortcut(window::Id, Key, bool),
    Input(Msg),
    Focus(window::Id, bool),
    Close(window::Id),
    Opened(window::Id),
}

fn open(size: Size) -> (window::Id, Task<Event>) {
    let icon = image::load_from_memory(include_bytes!("tide-torrent.png"))
        .expect("bundled desktop icon")
        .into_rgba8();
    let mut settings = window::Settings {
        icon: window::icon::from_rgba(icon.to_vec(), icon.width(), icon.height()).ok(),
        size,
        exit_on_close_request: false,
        min_size: Some(Size::new(480., 320.)),
        ..Default::default()
    };
    settings.platform_specific.application_id = "tide-torrent".into();
    let (id, task) = window::open(settings);
    (id, task.map(Event::Opened))
}

impl Desktop {
    pub fn boot() -> (Self, Task<Event>) {
        let (tx, rx) = iced::futures::channel::mpsc::channel(16);
        let mut app = App::boot(tx.clone());
        app.can_hide = app.queue.is_some() && crate::open::listen(tx);
        let hidden = app.can_hide
            && app.picker.is_none()
            && app.error.is_empty()
            && std::env::args().skip(1).eq(["--background"]);
        app.backend.visibility(if hidden {
            Visibility::Tray
        } else {
            Visibility::Focused
        });
        let (main, task) = if hidden {
            (window::Id::unique(), Task::none())
        } else {
            open(Size::new(870., 570.))
        };
        (
            Self {
                app,
                main,
                hidden,
                focused: false,
                files: None,
            },
            Task::batch([task, Task::run(rx, Event::Input)]),
        )
    }

    pub fn title(&self, id: window::Id) -> String {
        if id == self.main {
            "Tide".into()
        } else {
            "Tide - Choose files".into()
        }
    }

    pub fn subscription(&self) -> Subscription<Event> {
        Subscription::batch([
            if self.hidden {
                Subscription::run(crate::tray::listen)
            } else {
                Subscription::none()
            },
            window::close_requests().map(Event::Close),
            iced::event::listen_with(|event, status, id| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key,
                    modifiers,
                    repeat: false,
                    ..
                }) if modifiers.command() || matches!(key, Key::Named(Named::Escape)) => {
                    Some(Event::Shortcut(id, key, modifiers.command()))
                }
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: Key::Named(Named::Tab),
                    modifiers,
                    ..
                }) if status == iced::event::Status::Ignored => Some(Event::Tab(modifiers.shift())),
                iced::Event::Window(window::Event::Focused) => Some(Event::Focus(id, true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Event::Focus(id, false)),
                _ => None,
            }),
            self.app
                .subscription(self.focused, self.hidden)
                .map(Event::Input),
        ])
    }

    pub fn update(&mut self, event: Event) -> Task<Event> {
        match event {
            Event::Quit => return iced::exit(),
            Event::Tab(back) => {
                return if back {
                    operation::focus_previous()
                } else {
                    operation::focus_next()
                };
            }
            Event::Shortcut(id, key, command) => {
                let msg = match (key.as_ref(), command) {
                    (Key::Named(Named::Escape), false) if Some(id) == self.files => {
                        Msg::CancelFiles
                    }
                    (Key::Character("f"), true) if Some(id) == self.files => {
                        return operation::focus("file-search");
                    }
                    _ if id != self.main => return Task::none(),
                    (Key::Named(Named::Escape), false) if self.app.draft.is_some() => Msg::Settings,
                    (Key::Character(","), true) if self.app.draft.is_none() => Msg::Settings,
                    _ if self.app.draft.is_some() => return Task::none(),
                    (Key::Character("f"), true) if !self.app.jobs.is_empty() => {
                        self.app.composing = false;
                        return Task::batch([
                            operation::snap_to("queue", operation::RelativeOffset::START),
                            operation::focus("search"),
                        ]);
                    }
                    (Key::Named(Named::Escape), false) if self.app.list.filtered() => {
                        self.app.list = Default::default();
                        return operation::snap_to("queue", operation::RelativeOffset::START);
                    }
                    (Key::Character("n"), true) => Msg::Compose(true),
                    (Key::Named(Named::Enter), true)
                        if self.app.composing && !self.app.input.text().trim().is_empty() =>
                    {
                        Msg::Add
                    }
                    _ => return Task::none(),
                };
                return self.update(Event::Input(msg));
            }
            Event::Input(msg @ Msg::Files(_)) => {
                self.app.update(msg);
                return operation::snap_to("file-list", operation::RelativeOffset::START);
            }
            Event::Input(msg @ Msg::Page(_)) => {
                self.app.update(msg);
                return operation::snap_to("queue", operation::RelativeOffset::START);
            }
            Event::Input(msg @ (Msg::Compose(true) | Msg::DropFile(_))) => {
                self.app.update(msg);
                return show_form();
            }
            Event::Focus(id, focus) => {
                if id == self.main && !self.hidden {
                    self.focused = focus;
                    self.app.backend.visibility(if focus {
                        Visibility::Focused
                    } else {
                        Visibility::Unfocused
                    });
                    if focus {
                        self.app.update(Msg::Tick)
                    }
                }
            }
            Event::Input(Msg::Background) if self.app.can_hide && self.files.is_none() => {
                self.hidden = true;
                self.app.backend.visibility(Visibility::Tray);
                self.focused = false;
                return window::close(self.main);
            }
            Event::Input(Msg::Open(input)) => {
                if !input.is_empty() {
                    self.app.update(Msg::Open(input.clone()));
                }
                if self.hidden {
                    self.app.update(Msg::Tick);
                    let (id, task) = open(Size::new(870., 570.));
                    self.main = id;
                    self.hidden = false;
                    self.app.backend.visibility(Visibility::Focused);
                    return task;
                }
                return Task::batch([
                    window::minimize(self.main, false),
                    window::gain_focus(self.main),
                    if input.is_empty() {
                        Task::none()
                    } else {
                        show_form()
                    },
                ]);
            }
            Event::Close(id) if id == self.main => return iced::exit(),
            Event::Close(id) if Some(id) == self.files => self.app.update(Msg::CancelFiles),
            Event::Close(_) => return Task::none(),
            Event::Opened(id) if id != self.main => return Task::none(),
            Event::Opened(_) => {}
            Event::Input(msg) => self.app.update(msg),
        }
        match (self.files, self.app.picker.is_some()) {
            (None, true) => {
                let (id, task) = open(Size::new(740., 610.));
                self.files = Some(id);
                task
            }
            (Some(id), false) => {
                self.files = None;
                window::close(id)
            }
            _ => Task::none(),
        }
    }

    pub fn view(&self, id: window::Id) -> Element<'_, Event> {
        if id == self.main {
            self.app.view().map(Event::Input)
        } else if let Some(p) = &self.app.picker {
            p.view(self.app.jobs[p.index].label(), &self.app.error)
                .map(Event::Input)
        } else {
            iced::widget::space().into()
        }
    }
}

#[test]
#[ignore = "requires aria2c"]
fn picker_tracks_its_torrent_when_queue_changes() {
    let root = tempfile::tempdir().unwrap();
    let mut desktop = Desktop {
        app: App::new(),
        main: window::Id::unique(),
        hidden: false,
        focused: true,
        files: None,
    };
    desktop.app.dir = root.path().display().to_string();
    desktop.app.temp.clear();
    for name in ["old", "first", "second"] {
        let path = root.path().join(format!("{name}.torrent"));
        std::fs::write(&path, b"test").unwrap();
        desktop.app.append(path.to_str().unwrap());
    }
    desktop.app.add().unwrap();
    desktop.app.jobs[0].status = "Done".into();
    let _ = desktop.update(Event::Input(Msg::Tick));
    let picker = desktop.files.unwrap();
    assert_ne!(picker, desktop.main);
    let _ = desktop.update(Event::Input(Msg::Remove(0)));
    let index = desktop.app.picker.as_ref().unwrap().index;
    assert_eq!(desktop.app.jobs[index].label(), "first.torrent");
    let _ = desktop.update(Event::Close(picker));
    assert_eq!(desktop.files, Some(picker));
    assert_eq!(desktop.app.jobs[0].label(), "second.torrent");
    let _ = desktop.update(Event::Shortcut(picker, Key::Named(Named::Escape), false));
    assert!(desktop.files.is_none());
    assert!(desktop.app.jobs.is_empty());
}

#[test]
fn shortcuts_respect_settings_and_preserve_input() {
    let mut d = Desktop {
        app: App::new(),
        main: window::Id::unique(),
        hidden: false,
        focused: true,
        files: None,
    };
    d.app.append("sample.torrent");
    let _ = d.update(Event::Input(Msg::Compose(false)));
    let _ = d.update(Event::Shortcut(d.main, Key::Character(",".into()), true));
    assert!(d.app.draft.is_some());
    let _ = d.update(Event::Shortcut(d.main, Key::Named(Named::Enter), true));
    assert!(d.app.jobs.is_empty());
    let _ = d.update(Event::Shortcut(d.main, Key::Named(Named::Escape), false));
    assert!(d.app.draft.is_none());
    let _ = d.update(Event::Shortcut(d.main, Key::Character("n".into()), true));
    assert!(d.app.composing);
    assert_eq!(d.app.input.text().trim(), "sample.torrent");
}
