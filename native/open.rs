// Desktop open requests only fill the input. Adding a torrent is always explicit.
use crate::Msg;
use iced::futures::channel::mpsc;
use std::{
    os::unix::{fs::FileTypeExt, net::UnixDatagram},
    path::PathBuf,
};

pub fn inputs() -> Vec<String> {
    std::env::args()
        .skip(1)
        .filter(|arg| arg != "--background")
        .map(|arg| {
            if let Some(path) = arg.strip_prefix("file://") {
                return percent_encoding::percent_decode_str(path)
                    .decode_utf8_lossy()
                    .into_owned();
            }
            if !arg.contains(':')
                && let Ok(path) = std::fs::canonicalize(&arg)
            {
                return path.to_string_lossy().into_owned();
            }
            arg
        })
        .collect()
}
fn socket() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("tide-torrent.sock"))
}
pub fn forwarded() -> bool {
    let inputs = inputs();
    let Some(path) = socket() else { return false };
    UnixDatagram::unbound()
        .and_then(|s| s.send_to(inputs.join("\n").as_bytes(), path))
        .is_ok()
}
pub fn listen(mut tx: mpsc::Sender<Msg>) -> bool {
    if let Some(path) = socket() {
        // Only the queue lock owner starts this subscription.
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket())
        {
            let _ = std::fs::remove_file(&path);
        }
        if let Ok(socket) = UnixDatagram::bind(path) {
            std::thread::spawn(move || {
                let mut data = vec![0; 262144];
                while let Ok(n) = socket.recv(&mut data) {
                    let input = String::from_utf8_lossy(&data[..n]).into_owned();
                    if let Err(e) = tx.try_send(Msg::Open(input))
                        && e.is_disconnected()
                    {
                        break;
                    }
                }
            });
            return true;
        }
    }
    false
}
