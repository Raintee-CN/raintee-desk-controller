use super::{transport::Reply, *};
use std::{fs, time::Duration};
fn parse(v: Value) -> Request {
    serde_json::from_value(v).unwrap()
}
fn request(id: Uuid, op: &str) -> Request {
    parse(json!({"op":op,"session":id}))
}
fn desk() -> (Desk, Uuid, mpsc::Receiver<Value>) {
    let path = std::env::temp_dir().join(format!("lk-test-{}.json", Uuid::new_v4()));
    let mut d = Desk::load(path);
    let id = Uuid::new_v4();
    let (tx, rx) = mpsc::channel(15);
    let (cancel, _) = oneshot::channel();
    d.live = Some(Session {
        id,
        profile: "test".into(),
        tx,
        _cancel: cancel,
        grant: None,
        activity: Instant::now(),
        job: None,
        size: (80, 25),
    });
    d.phase = Phase::Connecting;
    d.reply(id, Reply::Ready).unwrap();
    (d, id, rx)
}
fn grant(d: &Desk) -> Uuid {
    serde_json::from_value(d.status()["grant"].clone()).unwrap()
}

#[test]
fn rejects_free_text_extra_fields_credentials_and_nonlocal_paths() {
    for v in [
        json!({"action":"status","token":"unused"}),
        json!({"action":"run","grant":Uuid::new_v4(),"task":"uptime; other"}),
        json!({"action":"run","grant":Uuid::new_v4(),"task":"disk","host":"other"}),
        json!({"action":"input","data":"test"}),
        json!({"action":"grant"}),
    ] {
        assert!(serde_json::from_value::<AiRequest>(v).is_err());
    }
    let path = if cfg!(windows) {
        "C:/fixture/userkey"
    } else {
        "/fixture/userkey"
    };
    let mut profile = json!({"id":"","name":"test","host":"example.invalid","port":22,"user":"fixture",
      "keyPath":path,"fingerprint":format!("SHA256:{}","A".repeat(43))});
    assert!(
        serde_json::from_value::<Profile>(profile.clone())
            .unwrap()
            .validate()
            .is_ok()
    );
    for path in [
        "../key",
        "//example.invalid/share/key",
        "~/fixture/key",
        "$HOME/fixture/key",
        "/fixture/../key",
        r"\\example.invalid\share\key",
        r"C:\dir\..\file",
        r"C:\dir\file:stream",
    ] {
        profile["keyPath"] = json!(path);
        assert!(
            serde_json::from_value::<Profile>(profile.clone())
                .unwrap()
                .validate()
                .is_err()
        );
    }
    profile["password"] = json!("test");
    assert!(serde_json::from_value::<Profile>(profile).is_err());
}

#[test]
fn handoff_interrupts_running_query_and_never_shares_pty() {
    let (mut d, id, mut rx) = desk();
    assert_eq!(d.phase, Phase::Paused);
    assert!(d.status()["grant"].is_null());
    d.control(request(id, "grant")).unwrap();
    let first = grant(&d);
    let mut waiting = d.begin(first, Task::Uptime).unwrap();
    let command = rx.try_recv().unwrap();
    assert!(d.begin(first, Task::Disk).is_err());
    assert!(d.control(request(Uuid::new_v4(), "take")).is_err());
    d.control(request(id, "take")).unwrap();
    assert_eq!(d.phase, Phase::Taking);
    assert_eq!(rx.try_recv().unwrap()["op"], "stop");
    assert_eq!(waiting.try_recv().unwrap()["ok"], false);
    assert!(d.begin(first, Task::Memory).is_err());
    assert!(rx.try_recv().is_err());
    let done = Reply::Exit {
        id: command["id"].as_str().unwrap().into(),
        code: 130,
    };
    d.reply(id, done).unwrap();
    assert_eq!(rx.try_recv().unwrap()["op"], "manual");
    assert_eq!(d.phase, Phase::Manual);
    let encoded = STANDARD.encode("manual-private");
    d.reply(
        id,
        Reply::Output {
            id: "manual".into(),
            data: encoded.clone(),
        },
    )
    .unwrap();
    assert!(!d.status().to_string().contains(&encoded));
    let cursor = d.seq;
    assert!(d.snapshot(cursor)["events"].as_array().unwrap().is_empty());
    d.control(request(id, "grant")).unwrap();
    assert_eq!(rx.try_recv().unwrap()["op"], "endManual");
    assert!(d.status()["grant"].is_null());
    assert!(d.begin(first, Task::Disk).is_err());
    d.reply(
        id,
        Reply::Exit {
            id: "manual".into(),
            code: 130,
        },
    )
    .unwrap();
    assert!(!d.snapshot(0).to_string().contains(&encoded));
    assert_ne!(grant(&d), first);
    assert!(d.begin(first, Task::Load).is_err());
    assert!(d.begin(grant(&d), Task::Load).is_ok());
}
#[test]
fn revoked_expired_and_stale_connections_fail_closed() {
    let (mut d, id, _rx) = desk();
    d.control(request(id, "grant")).unwrap();
    let old = grant(&d);
    d.control(request(id, "pause")).unwrap();
    assert!(d.begin(old, Task::Load).is_err());
    d.control(request(id, "grant")).unwrap();
    let fresh = grant(&d);
    d.live.as_mut().unwrap().activity = Instant::now() - TTL;
    assert!(d.begin(fresh, Task::Load).is_err());
    assert_eq!(d.phase, Phase::Paused);
    d.reply(
        Uuid::new_v4(),
        Reply::Error {
            message: "late".into(),
        },
    )
    .unwrap();
    assert_eq!(d.phase, Phase::Paused);
    d.control(request(id, "disconnect")).unwrap();
    assert!(d.events.is_empty() && d.live.is_none());
    assert!(d.control(request(id, "grant")).is_err());
}

#[test]
fn bounded_transcript_and_no_terminal_control_sequences_in_ai_output() {
    let (mut d, id, mut rx) = desk();
    for _ in 0..400 {
        d.event("ai", "x".repeat(1000));
    }
    assert!(d.bytes <= LIMIT);
    d.control(request(id, "grant")).unwrap();
    let mut waiting = d.begin(grant(&d), Task::Disk).unwrap();
    let op = rx.try_recv().unwrap();
    let key = op["id"].as_str().unwrap().to_owned();
    let data = STANDARD.encode(b"\x1bquery\r\n");
    d.reply(
        id,
        Reply::Output {
            id: key.clone(),
            data,
        },
    )
    .unwrap();
    d.reply(id, Reply::Exit { id: key, code: 0 }).unwrap();
    let output = waiting.try_recv().unwrap();
    assert_eq!(
        output,
        json!({"ok":true,"task":"disk","code":0,"output":"query\n"})
    );
}

#[test]
fn malformed_profile_store_is_never_replaced() {
    let path = std::env::temp_dir().join(format!("lk-test-{}.json", Uuid::new_v4()));
    fs::write(&path, b"invalid").unwrap();
    let mut d = Desk::load(path.clone());
    assert!(
        d.edit(parse(json!({"op":"delete","id":"unknown"})))
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"invalid");
    fs::remove_file(path).unwrap();
}

#[test]
fn exclusive_guard_covers_editor_until_release() {
    let dir = std::env::temp_dir().join(format!("lk-test-{}", Uuid::new_v4()));
    let service = Service::new(dir);
    let guard = Arc::new(tokio::sync::Mutex::new(()));
    let acquire = || guard.clone().try_lock_owned().map_err(|_| BUSY);
    let protect = || parse(json!({"op":"protect"}));
    let other = acquire().unwrap();
    assert_eq!(service.control(protect(), acquire).unwrap_err(), BUSY);
    assert!(!service.is_active());
    drop(other);
    service.control(protect(), acquire).unwrap();
    assert!(service.is_active() && acquire().is_err());
    service.control(protect(), acquire).unwrap();
    service.end(false);
    assert!(service.is_active() && acquire().is_err());
    service
        .control(parse(json!({"op":"release"})), acquire)
        .unwrap();
    assert!(!service.is_active() && acquire().is_ok());
}

#[tokio::test]
async fn release_cancels_pending_query_and_requires_fresh_grant() {
    let (d, id, mut rx) = desk();
    let service = Service(Arc::new(Mutex::new(d)));
    let guard = Arc::new(tokio::sync::Mutex::new(()));
    let control = |op| {
        service.control(request(id, op), || {
            guard.clone().try_lock_owned().map_err(|_| BUSY)
        })
    };
    control("protect").unwrap();
    control("grant").unwrap();
    let old = grant(&service.0.lock());
    let mut waiting = service.0.lock().begin(old, Task::Disk).unwrap();
    let job_id = rx.try_recv().unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(control("release").unwrap()["phase"], "paused");
    assert_eq!(rx.try_recv().unwrap()["op"], "stop");
    assert_eq!(waiting.try_recv().unwrap()["ok"], false);
    assert!(control("grant").is_err());
    assert!(service.is_active() && guard.try_lock().is_err());
    service
        .0
        .lock()
        .reply(
            id,
            Reply::Exit {
                id: job_id,
                code: 130,
            },
        )
        .unwrap();
    control("protect").unwrap();
    assert_eq!(
        service
            .request(AiRequest::Run {
                grant: old,
                task: Task::Load
            })
            .await["ok"],
        false
    );
    assert!(rx.try_recv().is_err());
    control("grant").unwrap();
    assert_ne!(grant(&service.0.lock()), old);
    service.end(true);
    assert!(!service.is_active() && guard.try_lock().is_ok());
}

#[test]
fn browser_detach_during_handoff_cannot_restore_ai() {
    let (mut d, id, _rx) = desk();
    d.control(request(id, "take")).unwrap();
    d.control(request(id, "grant")).unwrap();
    assert_eq!(d.phase, Phase::Returning);
    let service = Service(Arc::new(Mutex::new(d)));
    service.pause_ai();
    let mut d = service.0.lock();
    assert!(d.control(request(id, "grant")).is_err());
    d.reply(
        id,
        Reply::Exit {
            id: "manual".into(),
            code: 0,
        },
    )
    .unwrap();
    assert_eq!(d.phase, Phase::Paused);
    assert!(d.status()["grant"].is_null());
}

#[cfg(unix)]
#[test]
fn unix_store_rejects_public_files_and_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = std::env::temp_dir().join(format!("lk-test-{}", Uuid::new_v4()));
    let path = dir.join("ssh-profiles.json");
    profiles::write(&path, &[]).unwrap();
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    assert!(profiles::read(&path).is_ok());
    let link = dir.join("link");
    symlink(&path, &link).unwrap();
    assert!(profiles::read(&link).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(profiles::read(&path).is_err());
    fs::remove_file(path).unwrap();
    assert!(profiles::read(&link).is_err());
    fs::remove_file(link).unwrap();
    fs::remove_dir(dir).unwrap();
}

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::write(self.0.join("done"), b"");
    }
}
async fn wait_for(check: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(25), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for local SSH fixture");
}
#[tokio::test]
#[ignore = "requires Go and the target/debug/lingkong-ssh helper"]
async fn desktop_live_helper() {
    let dir = std::env::temp_dir().join(format!("lingkong-loopback-{}", Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir.clone());
    let mut server = tokio::process::Command::new("go")
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ssh"))
        .args([
            "test",
            "-mod=readonly",
            "-run",
            "^TestDesktopFixture$",
            "-count=1",
            "-timeout",
            "90s",
            ".",
        ])
        .env("LINGKONG_SSH_FIXTURE", &dir)
        .spawn()
        .unwrap();
    let desc = dir.join("fixture.json");
    wait_for(|| desc.is_file()).await;
    let profile: Value = serde_json::from_slice(&fs::read(&desc).unwrap()).unwrap();
    let store = dir.join("ssh-profiles.json");
    let service = Service::new(dir.clone());
    let id = {
        let mut d = service.0.lock();
        d.edit(parse(json!({"op":"save","profile":profile})))
            .unwrap();
        let profile_id = d.profiles[0].id.clone();
        assert_eq!(profiles::read(&store).unwrap()[0].id, profile_id);
        d.connect(parse(json!({"op":"connect","id":profile_id})), &service)
            .unwrap();
        d.live.as_ref().unwrap().id
    };
    wait_for(|| service.0.lock().phase != Phase::Connecting).await;
    let old = {
        let mut d = service.0.lock();
        assert_eq!(d.phase, Phase::Paused, "{:?}", d.error);
        d.control(request(id, "grant")).unwrap();
        grant(&d)
    };
    let resp = service
        .request(AiRequest::Run {
            grant: old,
            task: Task::Uptime,
        })
        .await;
    assert_eq!(resp["code"], 0);
    assert_eq!(resp["output"], "diagnostic complete");
    let mut pending = service.0.lock().begin(old, Task::Load).unwrap();
    wait_for(|| {
        service
            .0
            .lock()
            .events
            .iter()
            .any(|e| e.kind == "ai" && e.text.contains("pending"))
    })
    .await;
    service.0.lock().control(request(id, "take")).unwrap();
    assert_eq!(pending.try_recv().unwrap()["ok"], false);
    wait_for(|| service.0.lock().events.iter().any(|e| e.kind == "manual")).await;
    let echo = STANDARD.encode("human only");
    service
        .0
        .lock()
        .control(parse(json!({"op":"input","session":id,"data":echo})))
        .unwrap();
    wait_for(|| {
        service
            .0
            .lock()
            .events
            .iter()
            .any(|e| e.kind == "manual" && e.text == echo)
    })
    .await;
    assert_eq!(
        service
            .request(AiRequest::Run {
                grant: old,
                task: Task::Disk
            })
            .await["ok"],
        false
    );
    service.0.lock().control(request(id, "grant")).unwrap();
    wait_for(|| service.0.lock().phase == Phase::Ai).await;
    let new = grant(&service.0.lock());
    assert_ne!(new, old);
    assert_eq!(
        service
            .request(AiRequest::Run {
                grant: old,
                task: Task::Uptime
            })
            .await["ok"],
        false
    );
    assert_eq!(
        service
            .request(AiRequest::Run {
                grant: new,
                task: Task::Uptime
            })
            .await["code"],
        0
    );
    service.end(true);
    drop(fixture);
    assert!(server.wait().await.unwrap().success());
    for path in [desc, store, dir.join("done")] {
        fs::remove_file(path).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}
