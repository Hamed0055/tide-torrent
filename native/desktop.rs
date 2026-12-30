use crate::{App, Msg, engine::Visibility, picker::Action};
use iced::keyboard::{Key, key::Named};
use iced::widget::operation;
use std::collections::HashMap;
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
    files: HashMap<usize, window::Id>,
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
    static ICON: std::sync::OnceLock<Option<window::Icon>> = std::sync::OnceLock::new();
    let icon = ICON.get_or_init(|| {
        let rgba = image::load_from_memory(include_bytes!("tide-torrent.png"))
            .expect("bundled desktop icon")
            .into_rgba8();
        let (w, h) = rgba.dimensions();
        window::icon::from_rgba(rgba.into_raw(), w, h).ok()
    });
    let mut settings = window::Settings {
        icon: icon.clone(),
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
            && app.jobs.iter().all(|j| j.picker().is_none())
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
                files: HashMap::new(),
            },
            Task::batch([task, Task::run(rx, Event::Input)]),
        )
    }

    pub fn title(&self, id: window::Id) -> String {
        if id == self.main {
            "Tide".into()
        } else if let Some((job, _)) = self.picker(id) {
            format!("Tide - Choose files - {}", job.label())
        } else {
            "Tide - Choose files".into()
        }
    }

    fn picker(&self, id: window::Id) -> Option<(&crate::Job, &crate::picker::Picker)> {
        self.app.jobs.iter().find_map(|j| {
            let p = j.picker()?;
            (self.files.get(&j.batch) == Some(&id)).then_some((j, p))
        })
    }

    fn sync_pickers(&mut self) -> Task<Event> {
        let mut tasks = Vec::new();
        self.files.retain(|batch, id| {
            let keep = self
                .app
                .jobs
                .iter()
                .any(|j| j.batch == *batch && j.picker().is_some());
            if !keep {
                tasks.push(window::close(*id));
            }
            keep
        });
        for job in &self.app.jobs {
            if job.picker().is_some() {
                self.files.entry(job.batch).or_insert_with(|| {
                    let (id, task) = open(Size::new(740., 610.));
                    tasks.push(task);
                    id
                });
            }
        }
        Task::batch(tasks)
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
                if id != self.main {
                    let Some((_, p)) = self.picker(id) else {
                        return Task::none();
                    };
                    return match (key.as_ref(), command) {
                        (Key::Named(Named::Escape), false) => {
                            self.update(Event::Input(Msg::Files(p.id, Action::Cancel)))
                        }
                        (Key::Character("f"), true) => {
                            operation::focus(format!("file-search-{}", p.id))
                        }
                        (Key::Character("n"), true) => {
                            let mut tasks = vec![
                                window::minimize(self.main, false),
                                window::gain_focus(self.main),
                            ];
                            if self.app.draft.is_none() {
                                self.app.composing = true;
                                tasks.push(show_form());
                            }
                            Task::batch(tasks)
                        }
                        _ => Task::none(),
                    };
                }
                let msg = match (key.as_ref(), command) {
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
            Event::Input(
                msg @ Msg::Files(id, Action::Page(_) | Action::Search(_) | Action::Largest(_)),
            ) => {
                self.app.update(msg);
                return operation::snap_to(
                    format!("file-list-{id}"),
                    operation::RelativeOffset::START,
                );
            }
            Event::Input(Msg::ShowFiles(batch)) => {
                if let Some(&id) = self.files.get(&batch) {
                    return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
                }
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
            Event::Input(Msg::Background) if self.app.can_hide && self.files.is_empty() => {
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
            Event::Close(id) => {
                if let Some((_, p)) = self.picker(id) {
                    self.app.update(Msg::Files(p.id, Action::Cancel));
                }
            }
            Event::Opened(id) if id != self.main => return Task::none(),
            Event::Opened(_) => {}
            Event::Input(msg) => self.app.update(msg),
        }
        self.sync_pickers()
    }

    pub fn view(&self, id: window::Id) -> Element<'_, Event> {
        if id == self.main {
            self.app.view().map(Event::Input)
        } else if let Some((job, p)) = self.picker(id) {
            p.view(job.label())
                .map(move |a| Event::Input(Msg::Files(p.id, a)))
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
        files: HashMap::new(),
    };
    desktop.app.dir = root.path().display().to_string();
    desktop.app.temp.clear();
    for name in ["old", "first", "second"] {
        let path = root.path().join(format!("{name}.torrent"));
        std::fs::write(&path, b"test").unwrap();
        desktop.app.append(path.to_str().unwrap());
    }
    desktop.app.add(false).unwrap();
    desktop.app.jobs[0].status = "Done".into();
    let _ = desktop.update(Event::Input(Msg::Tick));
    let picker = *desktop.files.values().next().unwrap();
    assert_ne!(picker, desktop.main);
    let _ = desktop.update(Event::Input(Msg::Remove(0)));
    assert_eq!(desktop.picker(picker).unwrap().0.label(), "first.torrent");
    let _ = desktop.update(Event::Close(picker));
    assert_eq!(desktop.files.values().next(), Some(&picker));
    assert_eq!(desktop.app.jobs[0].label(), "second.torrent");
    let _ = desktop.update(Event::Shortcut(picker, Key::Named(Named::Escape), false));
    assert!(desktop.files.is_empty());
    assert!(desktop.app.jobs.is_empty());
}

#[test]
fn shortcuts_respect_settings_and_preserve_input() {
    let mut d = Desktop {
        app: App::new(),
        main: window::Id::unique(),
        hidden: false,
        focused: true,
        files: HashMap::new(),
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

#[test]
#[ignore = "requires aria2c"]
fn pasted_link_gets_its_own_picker_while_first_lookup_stalls() {
    use iced::widget::text_editor;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };
    let root = tempfile::tempdir().unwrap();
    let mut d = Desktop {
        app: App::new(),
        main: window::Id::unique(),
        hidden: false,
        focused: true,
        files: HashMap::new(),
    };
    d.app.restore(root.path().join("queue.json")).unwrap();
    d.app.dir = root.path().to_string_lossy().into_owned();
    d.app.temp.clear();
    d.app.settings.limited = true;
    let (tx, mut rx) = iced::futures::channel::mpsc::channel(16);
    d.app.notify = Some(tx);
    let stalled = TcpListener::bind("127.0.0.1:0").unwrap();
    d.app.append(&format!(
        "http://{}/slow.torrent",
        stalled.local_addr().unwrap()
    ));
    let _ = d.update(Event::Input(Msg::Add));
    let first = *d.files.values().next().unwrap();
    let old = d.picker(first).unwrap().1.id;
    let _ = d.update(Event::Input(Msg::Compose(false)));
    let _ = d.update(Event::Shortcut(first, Key::Character("n".into()), true));
    assert!(d.app.composing && d.picker(first).is_some());
    let fast = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = format!("http://{}/fast.torrent", fast.local_addr().unwrap());
    let _ = d.update(Event::Input(Msg::Edit(text_editor::Action::Edit(
        text_editor::Edit::Paste(link.into()),
    ))));
    let _ = d.update(Event::Shortcut(d.main, Key::Named(Named::Enter), true));
    assert_eq!(d.files.len(), 2);
    let second = *d.files.values().find(|&&id| id != first).unwrap();
    assert_ne!(d.picker(second).unwrap().1.id, old);
    std::thread::spawn(move || {
        let (mut stream, _) = fast.accept().unwrap();
        stream.read_exact(&mut [0; 4]).unwrap();
        let torrent=b"d8:announce26:http://127.0.0.1:1/tracker4:infod6:lengthi3e4:name6:sample12:piece lengthi16384e6:pieces20:012345678901234567897:privatei1eee";
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/x-bittorrent\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",torrent.len()).unwrap();
        stream.write_all(torrent).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let _ = stream.read(&mut [0; 4096]);
    });
    // No timer ticks. The metadata worker must notify the app.
    for _ in 0..300 {
        if let Ok(msg) = rx.try_recv() {
            let _ = d.update(Event::Input(msg));
            if !d.picker(second).unwrap().1.loading() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(d.picker(first).unwrap().1.loading());
    assert!(!d.picker(second).unwrap().1.loading());
    let key = d.picker(second).unwrap().1.id;
    let _ = d.update(Event::Input(Msg::Files(key, Action::Toggle(None, false))));
    let _ = d.update(Event::Input(Msg::Files(key, Action::Download)));
    assert!(!d.picker(second).unwrap().1.error.is_empty());
    assert!(d.picker(first).unwrap().1.error.is_empty());
    let _ = d.update(Event::Close(first));
    let _ = d.update(Event::Input(Msg::Files(old, Action::Cancel)));
    assert_eq!(d.files.len(), 1);
    assert_eq!(d.picker(second).unwrap().0.label(), "fast.torrent");
    let _ = d.update(Event::Close(second));
    assert!(d.app.jobs.is_empty());
    assert_eq!(root.path().join("metadata").read_dir().unwrap().count(), 0);
}
