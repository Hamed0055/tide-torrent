use super::*;
use crate::settings::Mode;
#[test]
fn batch_rejection_is_atomic() {
    let mut app = App::new();
    app.input = text_editor::Content::with_text("https://example.org/a\n--exec=bad");
    assert!(app.add(false).is_err());
    assert!(app.jobs.is_empty());
}
#[test]
fn torrent_inputs() {
    let mut app = App::new();
    let root = tempfile::tempdir().unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    let file = root.path().join("file with spaces.torrent");
    std::fs::write(&file, b"").unwrap();
    app.update(Msg::DropFile(file));
    app.append("magnet:?xt=urn:btih:0123456789012345678901234567890123456789");
    app.append("magnet:?xt=urn:btih:0123456789012345678901234567890123456789&dn=other");
    app.append("https://example.org/a.torrent?x=1");
    app.add(false).unwrap();
    assert_eq!(app.jobs.len(), 3);
    for invalid in [
        "https://example.org/video.mp4",
        "https://example.org/torrent/123/page/",
        "magnet:?xt=bad",
        "--help",
    ] {
        assert!(validate(invalid).is_err())
    }
}

#[test]
fn magnet_requires_a_full_hex_filename() {
    let hash = "0123456789abcdef0123456789abcdef01234567";
    for prefix in ["/tmp/", "https://example.org/"] {
        assert_eq!(
            magnet_for(&format!("{prefix}{hash}.torrent")),
            Some(format!("magnet:?xt=urn:btih:{hash}"))
        );
    }
    assert_eq!(magnet_for("/tmp/test.torrent"), None);
}

#[test]
#[ignore = "requires aria2c"]
fn malformed_http_torrent_does_not_report_success() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = format!("http://{}/bad.torrent", server.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut request = [0; 4096];
        stream.read_exact(&mut request[..4]).unwrap();
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-bittorrent\r\nContent-Length: 5\r\nConnection: close\r\n\r\nd4:in").unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let _ = stream.read(&mut request);
    });
    check_invalid(&link);
}

#[cfg(test)]
fn check_invalid(link: &str) {
    let mut app = App::new();
    app.dir = std::env::temp_dir().display().to_string();
    app.input = text_editor::Content::with_text(link);
    app.update(Msg::Add);
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(50));
        app.update(Msg::Tick);
        if app.jobs[0].picker().is_none() && app.jobs[0].run.is_none() {
            break;
        }
    }
    assert_eq!(
        app.jobs[0].status, "Invalid torrent",
        "{}",
        app.jobs[0].detail
    );
}

#[test]
#[ignore = "requires aria2c"]
fn staged_torrent_moves_before_seeding() {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("done");
    std::fs::create_dir(&dest).unwrap();
    let stage = root.path().join("part");
    std::fs::create_dir(&stage).unwrap();
    std::fs::write(stage.join("sample"), b"abc").unwrap();
    let torrent = root.path().join("sample.torrent");
    std::fs::write(&torrent,b"d8:announce26:http://127.0.0.1:1/tracker4:infod6:lengthi3e4:name6:sample12:piece lengthi16384e6:pieces20:\xa9\x99\x3e\x36\x47\x06\x81\x6a\xba\x3e\x25\x71\x78\x50\xc2\x6c\x9c\xd0\xd8\x9d7:privatei1eee").unwrap();
    let mut app = App::new();
    let queue = root.path().join("queue.json");
    app.restore(queue.clone()).unwrap();
    app.dir = dest.display().to_string();
    app.temp = root.path().display().to_string();
    app.input = text_editor::Content::with_text(torrent.to_str().unwrap());
    app.seed = "Unlimited";
    app.add(false).unwrap();
    app.jobs[0].stage = Some(stage.clone());
    for _ in 0..50 {
        app.update(Msg::Tick);
        if app.jobs[0].picker().is_some_and(|p| !p.loading()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(app.jobs[0].run.is_none());
    app.update(Msg::Files(
        app.jobs[0].picker().unwrap().id,
        picker::Action::Download,
    ));
    assert!(app.jobs[0].plan.is_some());
    for _ in 0..150 {
        app.update(Msg::Tick);
        if app.jobs[0].reseed && app.jobs[0].stats.seed {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let job = &app.jobs[0];
    assert!(
        job.reseed && job.stats.seed,
        "{} {}",
        job.status,
        job.detail
    );
    assert!(!stage.exists());
    assert_eq!(std::fs::read(dest.join("sample")).unwrap(), b"abc");
    drop(app);
    assert!(dest.join("sample.aria2").exists());
    assert!(root.path().join("resume.json").exists());
    let mut app = App::new();
    app.restore(queue).unwrap();
    assert!(!root.path().join("resume.json").exists());
    wait_for_rpc(&mut app, |s| s.stats.seed && s.resumed);
    assert_eq!(app.jobs[0].seed, "Unlimited");
    assert_eq!(app.refresh_interval(false, true), None);
    assert!(app.refresh_interval(false, false) > app.refresh_interval(true, false));
    let limits = Settings {
        mode: Mode::Medium,
        limited: true,
        ..Settings::default()
    };
    let previous = app.jobs[0].run.as_ref().unwrap().snapshot.clone();
    // Speed alone leaves the transfer in place. Discovery changes require a new daemon.
    app.update(Msg::Apply(Settings {
        limited: false,
        ..limits
    }));
    assert!(std::sync::Arc::ptr_eq(
        &previous,
        &app.jobs[0].run.as_ref().unwrap().snapshot
    ));
    app.update(Msg::Apply(limits));
    assert!(!std::sync::Arc::ptr_eq(
        &previous,
        &app.jobs[0].run.as_ref().unwrap().snapshot
    ));
    for _ in 0..150 {
        app.update(Msg::Tick);
        if app.jobs[0]
            .run
            .as_ref()
            .is_some_and(|t| t.settings == limits && t.snapshot.lock().unwrap().stats.seed)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let worker = app.jobs[0].run.as_ref().unwrap();
    assert_eq!(worker.settings, limits);
    assert!(worker.snapshot.lock().unwrap().stats.seed);

    app.update(Msg::Pause(0));
    assert_eq!(app.refresh_interval(true, false), None);
    drop(app);
    let mut app = App::new();
    app.restore(root.path().join("queue.json")).unwrap();
    assert_eq!(app.settings, limits);
    app.update(Msg::Apply(Settings::default()));
    assert_eq!(app.jobs[0].status, "Paused");
    assert!(app.jobs[0].run.is_none());
    app.update(Msg::Pause(0));
    assert!(app.jobs[0].run.is_some());
    app.update(Msg::Stop(0));
    for _ in 0..100 {
        app.update(Msg::Tick);
        if app.jobs[0].run.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(app.jobs[0].run.is_none());
}

#[test]
fn duplicate_magnets_are_scoped_to_active_destination() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";
    app.append(magnet);
    app.add(false).unwrap();
    app.jobs[0].status = "Paused".into();
    app.append("magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567&dn=alias");
    assert!(app.add(false).is_err());
    app.dir = root.path().join("other").display().to_string();
    app.add(false).unwrap();
    app.jobs[1].status = "Done".into();
    app.append(magnet);
    app.add(false).unwrap();
    assert_eq!(app.jobs.len(), 3);
}

#[test]
#[ignore = "manual performance benchmark, run with --release"]
fn large_queue_view() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.temp.clear();
    app.dir = root.path().display().to_string();
    for i in 1..=100 {
        app.append(&format!("magnet:?xt=urn:btih:{i:040x}"));
    }
    app.add(false).unwrap();
    app.composing = false;
    for (i, j) in app.jobs.iter_mut().enumerate() {
        j.status = "Paused".into();
        j.plan = Some(picker::Plan {
            metadata: "test".into(),
            indices: "1".into(),
            skipped: vec![],
            files: (0..1000)
                .map(|k| (format!("Bundle{i}/files/{k}.bin"), 100))
                .collect(),
        });
    }
    const BUILDS: u32 = 40;
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for _ in 0..BUILDS {
            std::hint::black_box(app.view());
        }
        println!(
            "{:.3}",
            start.elapsed().as_secs_f64() * 1000. / f64::from(BUILDS)
        );
    }
}

#[test]
fn large_paused_queue_survives_streamed_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queue.json");
    let mut app = App::new();
    app.restore(path.clone()).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.append("https://example.org/archive.torrent");
    app.add(false).unwrap();
    let job = &mut app.jobs[0];
    job.status = "Paused".into();
    job.plan = Some(picker::Plan {
        metadata: root.path().join("archive.torrent"),
        indices: "1-2000".into(),
        skipped: vec![],
        files: (1..=2000)
            .map(|i| (format!("Archive/docs/{i}.txt"), i))
            .collect(),
    });
    drop(app);
    let mut restored = App::new();
    restored.restore(path).unwrap();
    let job = &restored.jobs[0];
    assert_eq!(job.label(), "Archive");
    assert!(job.run.is_none());
    assert_eq!(job.status, "Paused");
    let files = &job.plan.as_ref().unwrap().files;
    assert_eq!(files.len(), 2000);
    assert_eq!(
        files.last().unwrap(),
        &("Archive/docs/2000.txt".to_owned(), 2000)
    );
}

#[test]
#[ignore = "requires aria2c"]
fn download_all_releases_picker_and_preserves_choice() {
    let root = tempfile::tempdir().unwrap();
    let queue = root.path().join("queue.json");
    let mut app = App::new();
    app.restore(queue.clone()).unwrap();
    app.settings.limited = true;
    app.dir = root.path().display().to_string();
    app.temp.clear();
    let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&tr=http%3A%2F%2F127.0.0.1%3A1%2Fannounce";
    app.append(magnet);
    app.add(false).unwrap();
    app.update(Msg::Tick);
    assert!(app.jobs[0].picker().unwrap().loading());
    app.update(Msg::Files(
        app.jobs.iter().find_map(Job::picker).unwrap().id,
        picker::Action::All,
    ));
    assert!(app.jobs[0].picker().is_none() && app.jobs[0].fetch.is_some());
    app.append(magnet);
    assert!(app.add(false).is_err());
    app.update(Msg::Stop(0));
    assert!(app.jobs[0].fetch.is_none());
    drop(app);
    let mut app = App::new();
    app.restore(queue).unwrap();
    assert_eq!(app.jobs[0].status, "Stopped");
    assert!(app.jobs[0].all_files);
    app.update(Msg::Retry(0));
    assert!(app.jobs[0].picker().is_none() && app.jobs[0].fetch.is_some());
    app.update(Msg::Stop(0));
}

#[test]
#[ignore = "requires aria2c"]
fn slow_lookups_have_a_limit_and_release_slots() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.restore(root.path().join("queue.json")).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.settings.limited = true;
    for n in 1..=app.settings.queue.lookups + 1 {
        app.append(&format!(
            "magnet:?xt=urn:btih:{n:040x}&tr=http%3A%2F%2F127.0.0.1%3A1%2Fannounce"
        ));
    }
    app.add(false).unwrap();
    app.update(Msg::Tick);
    for _ in 0..=app.settings.queue.lookups {
        app.update(Msg::Files(
            app.jobs.iter().find_map(Job::picker).unwrap().id,
            picker::Action::All,
        ));
    }
    assert_eq!(
        app.jobs.iter().filter(|j| j.fetch.is_some()).count(),
        app.settings.queue.lookups
    );
    assert_eq!(app.jobs.last().unwrap().status, "Queued");
    app.update(Msg::Stop(0));
    assert!(app.jobs.last().unwrap().fetch.is_some());
}

#[test]
fn missing_working_directory_does_not_restart_at_destination() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.append("https://example.org/archive.torrent");
    app.add(false).unwrap();
    let stage = root.path().join("disconnected");
    let job = &mut app.jobs[0];
    job.stage = Some(stage.clone());
    job.status = "Queued".into();
    app.update(Msg::Tick);
    assert!(app.jobs[0].run.is_none());
    assert_eq!(app.jobs[0].status, "File conflict");
    assert!(!stage.exists());
}

#[test]
fn bulk_actions_match_names_and_status_across_pages() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    for i in 0..list::PAGE + 2 {
        app.append(&format!("https://example.org/Archive-{i}.torrent"));
    }
    app.append("https://example.org/other.torrent");
    app.add(false).unwrap();
    for j in &mut app.jobs {
        j.status = "Queued".into();
    }
    app.jobs[0].status = "Stopped".into();
    app.jobs.last_mut().unwrap().status = "Paused".into();
    app.update(Msg::Search("ARCHIVE".into()));
    app.update(Msg::Filter("Waiting"));
    app.update(Msg::Page(1));
    app.update(Msg::PauseMatches(true));
    assert_eq!(app.jobs[0].status, "Stopped");
    assert!(app.jobs[1..].iter().all(|j| j.status == "Paused"));
    app.update(Msg::Filter("Paused"));
    assert_eq!(app.list.page, 0);
    app.pause_matches(false).unwrap();
    assert_eq!(app.jobs[0].status, "Stopped");
    assert_eq!(app.jobs.last().unwrap().status, "Paused");
    assert!(
        app.jobs[1..list::PAGE + 2]
            .iter()
            .all(|j| j.status == "Queued")
    );
    app.update(Msg::ResetList);
    assert!(!app.list.filtered());
}

#[test]
fn view_changes_leave_queue_on_disk_untouched() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queue.json");
    let mut app = App::new();
    app.restore(path.clone()).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.append("https://example.org/item.torrent");
    app.add(false).unwrap();
    app.jobs[0].status = "Paused".into();
    app.checkpoint();
    app.update(Msg::Details(0));
    app.update(Msg::Search("Item".into()));
    app.update(Msg::Filter("Paused"));
    assert!(app.jobs[0].expanded);
    assert!(!path.with_extension("previous.json").exists());
    drop(app);
    let mut restored = App::new();
    restored.restore(path).unwrap();
    assert!(!restored.jobs[0].expanded && !restored.list.filtered());
}

#[test]
fn search_uses_the_full_decoded_name_but_not_tracker_parameters() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.append(&format!("magnet:?dn=Linux+%2B+Docs+{}-edition&xt=urn:btih:0123456789abcdef0123456789abcdef01234567&tr=private-tracker", "x".repeat(120)));
    app.add(false).unwrap();
    let job = &app.jobs[0];
    assert!(job.label().starts_with("Linux + Docs "));
    assert!(job.label().ends_with("..."));
    assert!(app.list.matches(job, "edition"));
    assert!(!app.list.matches(job, "private-tracker"));
}

#[test]
#[ignore = "requires aria2c"]
fn direct_download_all_verifies_existing_data_without_a_window() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.restore(root.path().join("queue.json")).unwrap();
    app.dir = root.path().to_string_lossy().into_owned();
    app.temp.clear();
    app.seed = "Off";
    let torrent = root.path().join("sample.torrent");
    std::fs::write(&torrent,b"d8:announce26:http://127.0.0.1:1/tracker4:infod6:lengthi3e4:name6:sample12:piece lengthi16384e6:pieces20:\xa9\x99\x3e\x36\x47\x06\x81\x6a\xba\x3e\x25\x71\x78\x50\xc2\x6c\x9c\xd0\xd8\x9d7:privatei1eee").unwrap();
    std::fs::write(root.path().join("sample"), b"abc").unwrap();
    app.append(torrent.to_str().unwrap());
    app.update(Msg::AddAll);
    assert!(app.jobs[0].all_files && app.input.text().trim().is_empty());
    for _ in 0..100 {
        assert!(app.jobs[0].picker().is_none());
        if app.jobs[0].status == "Already downloaded" {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        app.update(Msg::Tick);
    }
    assert_eq!(app.jobs[0].status, "Already downloaded");
    assert_eq!(std::fs::read(root.path().join("sample")).unwrap(), b"abc");
}

#[test]
#[ignore = "requires aria2c"]
fn queue_limits_preempt_and_resume_seeds_without_changing_manual_pauses() {
    use settings::Limits;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queue.json");
    let mut app = App::new();
    app.restore(path.clone()).unwrap();
    app.dir = root.path().to_string_lossy().into_owned();
    app.temp.clear();
    app.seed = "Unlimited";
    for n in 0..5 {
        let name = format!("item-{n}");
        let file = root.path().join(format!("{name}.torrent"));
        let mut torrent=format!("d8:announce26:http://127.0.0.1:1/tracker4:infod6:lengthi3e4:name6:{name}12:piece lengthi16384e6:pieces20:").into_bytes();
        torrent.extend_from_slice(b"\xa9\x99\x3e\x36\x47\x06\x81\x6a\xba\x3e\x25\x71\x78\x50\xc2\x6c\x9c\xd0\xd8\x9d7:privatei1eee");
        std::fs::write(&file, torrent).unwrap();
        if n < 2 {
            std::fs::write(root.path().join(&name), b"abc").unwrap();
        }
        app.append(file.to_str().unwrap());
    }
    app.add(false).unwrap();
    for (i, j) in app.jobs.iter_mut().enumerate() {
        j.reseed = i < 2;
        j.status = if i == 4 { "Paused" } else { "Queued" }.into();
    }
    let mut settings = Settings {
        limited: true,
        queue: Limits {
            downloads: 1,
            seeds: 1,
            total: 2,
            lookups: 2,
        },
        ..Default::default()
    };
    let states = |a: &App| a.jobs.iter().map(|j| j.status.clone()).collect::<Vec<_>>();
    app.update(Msg::Apply(settings));
    assert_eq!(
        states(&app),
        ["Running", "Queued", "Running", "Queued", "Paused"]
    );
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(40));
        app.update(Msg::Tick);
        if app.jobs[0].stats.seed {
            break;
        }
    }
    assert!(app.jobs[0].stats.seed);
    let old = app.jobs[0].run.as_ref().unwrap().snapshot.clone();
    settings.queue.downloads = 2;
    app.update(Msg::Apply(settings));
    assert_eq!(
        states(&app),
        ["Queued", "Queued", "Running", "Running", "Paused"]
    );
    assert!(app.jobs[0].run.as_ref().unwrap().paused);
    app.update(Msg::Pause(2));
    assert_eq!(
        states(&app),
        ["Running", "Queued", "Paused", "Running", "Paused"]
    );
    assert!(std::sync::Arc::ptr_eq(
        &old,
        &app.jobs[0].run.as_ref().unwrap().snapshot
    ));
    settings.queue.total = 0;
    settings.queue.seeds = 0;
    app.update(Msg::Apply(settings));
    assert_eq!(
        states(&app),
        ["Running", "Running", "Paused", "Running", "Paused"]
    );
    settings.queue.total = 1;
    app.update(Msg::Apply(settings));
    assert_eq!(
        states(&app),
        ["Queued", "Queued", "Paused", "Running", "Paused"]
    );
    app.update(Msg::Pause(3));
    assert_eq!(
        states(&app),
        ["Running", "Queued", "Paused", "Paused", "Paused"]
    );
    drop(app);
    let mut app = App::new();
    app.restore(path).unwrap();
    assert_eq!(app.settings, settings);
    assert_eq!(
        states(&app),
        ["Running", "Queued", "Paused", "Paused", "Paused"]
    );
}

#[test]
#[ignore = "requires aria2c"]
fn lowering_and_raising_lookup_limit_keeps_the_other_chooser() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.restore(root.path().join("queue.json")).unwrap();
    app.temp.clear();
    app.dir = root.path().to_string_lossy().into_owned();
    app.settings.limited = true;
    for i in 1..=2 {
        app.append(&format!(
            "magnet:?xt=urn:btih:{i:040x}&tr=http%3A%2F%2F127.0.0.1%3A1%2Fannounce"
        ));
        app.update(Msg::Add);
    }
    assert!(app.jobs.iter().all(Job::fetching));
    let mut s = app.settings;
    s.queue.lookups = 1;
    app.update(Msg::Apply(s));
    assert!(app.jobs[0].fetching());
    assert!(app.jobs[1].picker().unwrap().waiting());
    s.queue.lookups = 2;
    app.update(Msg::Apply(s));
    assert!(app.jobs.iter().all(Job::fetching));
    assert_eq!(app.jobs.iter().filter_map(Job::picker).count(), 2);
}

#[test]
#[ignore = "requires aria2c"]
fn magnet_fallback_does_not_reuse_download_all_or_take_over_another_picker() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.restore(root.path().join("queue.json")).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.settings.limited = true;
    let file = root
        .path()
        .join("0123456789abcdef0123456789abcdef01234567.torrent");
    std::fs::write(&file, b"invalid").unwrap();
    app.append(file.to_str().unwrap());
    app.append("magnet:?xt=urn:btih:1234567890123456789012345678901234567890&tr=http%3A%2F%2F127.0.0.1%3A1%2Fannounce");
    app.add(false).unwrap();
    app.jobs[0].status = "Invalid torrent".into();
    app.jobs[0].all_files = true;
    app.update(Msg::Tick);
    let id = app.jobs[1].picker().unwrap().id;
    app.update(Msg::Magnet(0));
    assert_ne!(app.jobs[0].batch, app.jobs[1].batch);
    assert_eq!(app.jobs[1].picker().unwrap().id, id);
    assert!(!app.jobs[0].all_files && app.jobs[0].picker().is_some());
}

fn wait_for_rpc(app: &mut App, ready: impl Fn(&engine::Snapshot) -> bool) {
    for _ in 0..200 {
        app.update(Msg::Tick);
        let job = &app.jobs[0];
        if let Some(run) = &job.run
            && ready(&run.snapshot.lock().unwrap())
        {
            return;
        }
        assert!(!job.failed(), "{} {}", job.status, job.detail);
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!(
        "RPC timed out: {} {}",
        app.jobs[0].status, app.jobs[0].detail
    );
}

#[test]
#[ignore = "requires aria2c"]
fn partial_download_resumes_and_changed_piece_is_rechecked() {
    use sha1::{Digest, Sha1};
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let queue = root.path().join("queue.json");
    let stage = root.path().join("stage");
    fs::create_dir(&stage).unwrap();
    let data = vec![7; 16384];
    let file = stage.join("sample");
    fs::write(&file, &data).unwrap();
    let meta = root.path().join("sample.torrent");
    let mut torrent = b"d8:announce26:http://127.0.0.1:1/tracker4:infod6:lengthi32768e4:name6:sample12:piece lengthi16384e6:pieces40:".to_vec();
    torrent.extend(Sha1::digest(&data));
    torrent.extend(Sha1::digest(&data));
    torrent.extend_from_slice(b"7:privatei1eee");
    fs::write(&meta, torrent).unwrap();
    let mut app = App::new();
    app.restore(queue.clone()).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.settings.limited = true;
    app.append(meta.to_str().unwrap());
    app.add(true).unwrap();
    app.jobs[0].stage = Some(stage.clone());
    app.jobs[0].plan = Some(picker::Plan {
        metadata: meta,
        files: vec![],
        indices: String::new(),
        skipped: vec![],
    });
    wait_for_rpc(&mut app, |s| s.stats.pct == 50. && !s.stats.checking);
    drop(app);
    assert!(stage.join("sample.aria2").is_file());
    assert!(root.path().join("resume.json").is_file());
    let mut app = App::new();
    app.restore(queue.clone()).unwrap();
    wait_for_rpc(&mut app, |s| s.resumed && s.stats.pct == 50.);
    drop(app);

    let mut contents = fs::read(&file).unwrap();
    contents[0] ^= 1;
    fs::write(&file, &contents).unwrap();
    let mut app = App::new();
    app.restore(queue).unwrap();
    wait_for_rpc(&mut app, |s| {
        !s.resumed && s.stats.total == 32768 && s.stats.pct == 0. && !s.stats.checking
    });
    assert_eq!(fs::read(file).unwrap(), contents);
}

#[test]
#[ignore = "requires aria2c"]
fn recheck_active_paused_and_finished_without_losing_intent() {
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let queue = root.path().join("queue.json");
    let file = root.path().join("sample");
    let meta = root.path().join("sample.torrent");
    fs::write(&meta,b"d8:announce26:http://127.0.0.1:1/tracker4:infod6:lengthi3e4:name6:sample12:piece lengthi16384e6:pieces20:\xa9\x99\x3e\x36\x47\x06\x81\x6a\xba\x3e\x25\x71\x78\x50\xc2\x6c\x9c\xd0\xd8\x9d7:privatei1eee").unwrap();
    fs::write(&file, b"abc").unwrap();
    let mut app = App::new();
    app.restore(queue.clone()).unwrap();
    app.dir = root.path().display().to_string();
    app.temp.clear();
    app.seed = "Unlimited";
    app.append(meta.to_str().unwrap());
    app.add(true).unwrap();
    let job = &mut app.jobs[0];
    job.reseed = true;
    job.plan = Some(picker::Plan {
        metadata: meta,
        files: vec![],
        indices: String::new(),
        skipped: vec![],
    });
    app.update(Msg::Apply(Settings {
        limited: true,
        ..Settings::default()
    }));
    wait_for_rpc(&mut app, |s| s.stats.seed);
    drop(app);

    let mut app = App::new();
    app.restore(queue.clone()).unwrap();
    wait_for_rpc(&mut app, |s| s.stats.seed && s.resumed);
    fs::write(&file, b"xyz").unwrap();
    app.update(Msg::Recheck(0));
    assert_eq!(app.jobs[0].display_status(), "Checking files");
    wait_for_rpc(&mut app, |s| {
        !s.resumed && !s.stats.checking && s.stats.total == 3 && s.stats.pct == 0.
    });
    assert!(
        app.jobs[0].detail.contains("0.0% complete"),
        "{}",
        app.jobs[0].detail
    );
    assert!(!app.jobs[0].stats.seed);
    assert!(!app.jobs[0].seed_slot());
    app.update(Msg::Pause(0));
    drop(app);
    let mut app = App::new();
    app.restore(queue.clone()).unwrap();
    for (status, bytes, expected) in [
        ("Paused", "xyz", 0.),
        ("Stopped", "abc", 100.),
        ("Done", "abc", 100.),
    ] {
        fs::write(&file, bytes).unwrap();
        app.jobs[0].status = status.into();
        app.update(Msg::Recheck(0));
        assert_eq!(app.jobs[0].display_status(), "Checking files");
        for _ in 0..100 {
            app.update(Msg::Tick);
            if app.jobs[0].disk_task.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let job = &app.jobs[0];
        assert_eq!(job.status, status);
        assert!(job.run.is_none() && job.disk_task.is_none());
        assert_eq!(job.stats.pct, expected, "{}", job.detail);
        assert_eq!(fs::read(&file).unwrap(), bytes.as_bytes());
    }
}
