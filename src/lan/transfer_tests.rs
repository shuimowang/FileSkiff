use super::*;
use std::sync::Arc;
use tempfile::{TempDir, tempdir};

fn wait(job: &Job, phase: &str) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        {
            let state = job.lock();
            if state.view.phase == phase {
                return;
            }
            assert!(
                !state.view.finished() && Instant::now() < deadline,
                "waiting for {phase}, got {}: {}",
                state.view.phase,
                state.view.message
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn start(task: Task) -> (Arc<Job>, thread::JoinHandle<()>) {
    let job = Arc::new(Job::default());
    let worker = job.clone();
    let handle = thread::spawn(move || worker.finish(task.run(&worker)));
    (job, handle)
}

fn listen() -> (TempDir, Server, SocketAddrV4) {
    let dest = tempdir().unwrap();
    let server = Server::bind(dest.path(), vec![Ipv4Addr::LOCALHOST], false).unwrap();
    let address = server.addresses()[0].parse().unwrap();
    (dest, server, address)
}

#[test]
fn approve_before_writing_and_receipt_after_save() {
    let (dest, server, address) = listen();
    let src = tempdir().unwrap();
    let name = "费用清单 🚲.txt";
    let data = vec![0x5a; MAX_FRAME + 19];
    fs::write(src.path().join(name), &data).unwrap();
    fs::write(src.path().join("empty"), []).unwrap();
    fs::write(dest.path().join(name), b"original").unwrap();
    let paths = [name, "empty"]
        .iter()
        .map(|n| crate::clean_path(&src.path().join(n)))
        .collect();
    let code = server.code.clone();
    let (rx, listener) = start(Task::Receive(server));
    let (tx, sender) = start(Task::Send {
        paths,
        address,
        code,
    });
    wait(&rx, "confirm");
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 1);
    assert!(
        tx.lock()
            .view
            .files
            .iter()
            .all(|entry| !entry.saved && entry.done == 0)
    );
    rx.decision(true).unwrap();
    sender.join().unwrap();
    listener.join().unwrap();
    for job in [&tx, &rx] {
        let state = job.lock();
        assert_eq!(state.view.phase, "done", "{}", state.view.message);
        assert_eq!(state.view.files[0].saved_name, "费用清单 🚲 (1).txt");
        assert!(state.view.files.iter().all(|f| f.saved && f.done == f.size));
    }
    assert_eq!(fs::read(dest.path().join(name)).unwrap(), b"original");
    assert_eq!(
        fs::read(dest.path().join("费用清单 🚲 (1).txt")).unwrap(),
        data
    );
    assert_eq!(fs::metadata(dest.path().join("empty")).unwrap().len(), 0);
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 3);
}

#[test]
fn cancel_pending_offer_or_fail_checksum_without_publishing() {
    for abort in [true, false] {
        let (dest, server, address) = listen();
        let code = server.code.clone();
        let (rx, listener) = start(Task::Receive(server));
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(6)))
            .unwrap();
        let mut channel = channel::connect(stream, &code).unwrap();
        send_message(
            &mut channel,
            &Message::Offer {
                name: "test".into(),
                files: vec![FileInfo {
                    name: "test.txt".into(),
                    size: 3,
                }],
            },
        )
        .unwrap();
        wait(&rx, "confirm");
        if !abort {
            rx.decision(true).unwrap();
            assert!(matches!(
                read_message(&mut channel).unwrap(),
                Message::Accept
            ));
            channel.send(b"bad").unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while rx.lock().view.files[0].done != 3 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            let partial = fs::read_dir(dest.path())
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            assert!(fs::rename(&partial, dest.path().join("replaced")).is_err());
            assert!(fs::write(&partial, b"xxx").is_err());
            channel.send(&[0; 32]).unwrap();
        }
        drop(channel);
        wait(&rx, "error");
        listener.join().unwrap();
        assert!(!rx.lock().view.files[0].saved);
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
    }
}

#[test]
fn only_local_files_and_safe_flat_names() {
    for name in [
        "",
        "..",
        "sub/dir",
        r"..\a",
        "file:stream",
        "CON.txt",
        "com0",
        "LPT¹",
        "a.",
        "b ",
        "f\u{202e}txt.exe",
        "file\n.txt",
    ] {
        assert!(!safe_name(name), "{name:?}");
    }
    for path in [
        r"\\host\share\a",
        r"C:relative",
        r"C:\..\etc",
        r"C:\file:stream",
        r"\\.\C:\",
    ] {
        assert!(!local_path(Path::new(path)));
    }
    let long = format!("a.{}", "x".repeat(253));
    assert!(safe_name(&numbered_name(&long, 9999)));
    let offer = |len| {
        (0..len)
            .map(|_| FileInfo {
                name: "x".into(),
                size: 1,
            })
            .collect::<Vec<_>>()
    };
    assert!(valid_offer(&offer(0)).is_err());
    assert!(valid_offer(&offer(MAX_FILES + 1)).is_err());
    assert_eq!(valid_offer(&offer(MAX_FILES)).unwrap(), MAX_FILES as u64);
    assert!(
        valid_offer(&[FileInfo {
            name: "a".into(),
            size: u64::MAX
        }])
        .is_err()
    );
    assert!(
        sources(
            vec![crate::clean_path(tempdir().unwrap().path())],
            &Job::default()
        )
        .is_err()
    );
}

#[test]
fn target_is_pinned_during_pairing_and_released_on_stop() {
    let work = tempdir().unwrap();
    let inbox = work.path().join("inbox");
    let moved = work.path().join("moved");
    fs::create_dir(&inbox).unwrap();
    let server = Server::bind(&inbox, vec![Ipv4Addr::LOCALHOST], false).unwrap();
    assert!(fs::rename(&inbox, &moved).is_err());
    drop(server);
    fs::rename(&inbox, &moved).unwrap();
}
