use crate::{Msg, desktop::Event};
use iced::futures::{Stream, channel::mpsc};
use ksni::{TrayMethods, menu::StandardItem};

struct Tray(mpsc::Sender<Event>);
impl Tray {
    fn show(&mut self) {
        let _ = self.0.try_send(Event::Input(Msg::Open(String::new())));
    }
}
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "tide-torrent".into()
    }
    fn title(&self) -> String {
        "Tide".into()
    }
    fn icon_name(&self) -> String {
        "tide-torrent".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut data = image::load_from_memory(include_bytes!("tide-toolbar.png"))
            .unwrap()
            .thumbnail_exact(48, 48)
            .into_rgba8()
            .into_vec();
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.rotate_right(1)
        }
        vec![ksni::Icon {
            width: 48,
            height: 48,
            data,
        }]
    }
    fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
        self.show()
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Show Tide".into(),
                activate: Box::new(|tray: &mut Self, _| tray.show()),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit Tide".into(),
                activate: Box::new(|tray: &mut Self, _| {
                    let _ = tray.0.try_send(Event::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}
struct Service(ksni::Handle<Tray>);
impl Drop for Service {
    fn drop(&mut self) {
        drop(self.0.shutdown());
    }
}
pub fn listen() -> impl Stream<Item = Event> {
    iced::stream::channel(4, async |tx| match Tray(tx).spawn().await {
        Ok(handle) => {
            let _service = Service(handle);
            std::future::pending::<()>().await;
        }
        Err(e) => eprintln!("Tide tray unavailable: {e}"),
    })
}
