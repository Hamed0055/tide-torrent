//! One private aria2c child per queue. Only the controller thread calls RPC.
use crate::Settings;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub struct Daemon {
    child: Child,
    port: u16,
    token: String,
    _dir: tempfile::TempDir,
}

impl Daemon {
    pub fn launch(settings: Settings) -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let mut random = [0u8; 32];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        let secret = URL_SAFE_NO_PAD.encode(random);
        let conf = dir.path().join("aria.conf");
        fs::write(&conf, format!("rpc-secret={secret}\n"))?;
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let child = Command::new("aria2c")
            .current_dir(dir.path())
            .arg(format!("--conf-path={}", conf.display()))
            .arg(format!("--rpc-listen-port={port}"))
            .arg(format!("--stop-with-process={}", std::process::id()))
            .arg(format!("--enable-dht={}", !settings.limited))
            .arg(format!("--enable-peer-exchange={}", !settings.limited))
            .arg(format!(
                "--max-concurrent-downloads={}",
                crate::settings::MAX_ACTIVE
            ))
            .args([
                "--enable-rpc",
                "--rpc-listen-all=false",
                "--rpc-save-upload-metadata=false",
                "--rpc-max-request-size=64M",
                "--max-download-result=2000",
                "--bt-enable-lpd=false",
                "--enable-dht6=false",
                "--summary-interval=0",
                "--show-console-readout=false",
                "--check-integrity=true",
                "--allow-overwrite=false",
                "--auto-file-renaming=false",
                "--follow-torrent=mem",
                "--follow-metalink=false",
            ])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut d = Self {
            child,
            port,
            token: format!("token:{secret}"),
            _dir: dir,
        };
        for _ in 0..100 {
            if d.child.try_wait()?.is_some() {
                return Err(io::Error::other("aria2c exited during startup"));
            }
            if d.call("getVersion", vec![]).is_ok() {
                return Ok(d);
            }
            thread::sleep(Duration::from_millis(30));
        }
        Err(io::Error::other("aria2c did not become ready"))
    }
    pub fn call(&self, method: &str, mut args: Vec<Value>) -> io::Result<Value> {
        args.insert(0, json!(self.token));
        let body =
            json!({"jsonrpc":"2.0","id":"tide","method":format!("aria2.{method}"),"params":args})
                .to_string();
        let timeout = Duration::from_secs(4);
        let mut conn =
            TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), timeout)?;
        conn.set_read_timeout(Some(timeout))?;
        conn.set_write_timeout(Some(timeout))?;
        write!(
            conn,
            "POST /jsonrpc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            self.port,
            body.len(),
            body
        )?;
        let mut raw = String::new();
        conn.take(8 * 1024 * 1024).read_to_string(&mut raw)?;
        let (_, body) = raw
            .split_once("\r\n\r\n")
            .ok_or_else(|| io::Error::other("Incomplete aria2 response"))?;
        let mut response: Value = serde_json::from_str(body)?;
        if response["id"] != "tide" || response["result"].is_null() {
            let detail = response["error"]["message"]
                .as_str()
                .unwrap_or("Invalid response");
            return Err(io::Error::other(format!(
                "aria2 {method}: {}",
                detail.chars().take(220).collect::<String>()
            )));
        }
        Ok(response["result"].take())
    }
    pub fn shutdown(&mut self) -> bool {
        if matches!(self.child.try_wait(), Ok(None)) {
            // Signal only our child, even when RPC has stopped responding.
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGINT);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(Some(status)) = self.child.try_wait() {
                    // aria2 exits with IN_PROGRESS (7) after flushing unfinished jobs.
                    return matches!(status.code(), Some(0 | 7));
                }
                thread::sleep(Duration::from_millis(25));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        false
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        self.shutdown();
    }
}
