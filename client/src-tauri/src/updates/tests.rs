use super::*;
use serde_json::{Value, json};
use tauri::test::{mock_builder, mock_context, noop_assets};

fn config() -> Value {
    let cfg: Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    cfg["plugins"]["updater"].clone()
}

#[test]
fn public_update_config_enforces_signatures_and_no_downgrades() {
    let cfg = config();
    assert_eq!(
        cfg["endpoints"],
        json!([format!("{RELEASES}/latest/download/latest.json")])
    );
    assert_eq!(cfg["requireSignedVersion"], true);
    assert_eq!(cfg["allowDowngrades"], false);
    assert!(cfg.get("dangerousInsecureTransportProtocol").is_none());
    let parsed: tauri_plugin_updater::Config = serde_json::from_value(cfg).unwrap();
    assert!(!parsed.allow_downgrades && parsed.require_signed_version);
    assert!(
        !parsed.dangerous_insecure_transport_protocol && !parsed.dangerous_accept_invalid_certs
    );
}

#[test]
fn only_a_new_stable_release_from_our_repository() {
    let v = "0.8.1";
    let good = expected_asset(v);
    assert!(valid_asset("0.8.0", v, &good));
    for unsafe_version in ["0.8.0", "0.7.0", "0.9.0-rc.1", "0.9.0+test", "invalid"] {
        assert!(!valid_asset(
            "0.8.0",
            unsafe_version,
            &expected_asset(unsafe_version)
        ));
    }
    for other in [
        good.replace("https", "http"),
        good.replace("Raintee-CN", "other"),
        expected_asset("0.8.2"),
        format!("{good}?query=1"),
    ] {
        assert!(!valid_asset("0.8.0", v, &other));
    }
}

#[test]
fn installation_needs_matching_confirmation_and_managed_version() {
    let mut s = UpdateStatus::new(false);
    s.version = Some("0.8.1".into());
    s.phase = Phase::Ready;
    assert!(!s.can_install("0.8.1"));
    s.managed = true;
    assert!(!s.can_install("0.8.2"));
    assert!(s.can_install("0.8.1"));
    s.phase = Phase::Installing;
    assert!(!s.can_install("0.8.1"));
}

#[test]
fn concurrent_checks_and_stale_downloads_cannot_replace_ready_package() {
    let mut p = Pending::new(true);
    let id = p.begin_check().unwrap();
    assert!(p.begin_check().is_err());
    p.status.phase = Phase::Downloading;
    let (tx, mut rx) = oneshot::channel();
    p.cancel = Some(tx);
    p.status.downloaded = 1024;
    p.cancel_download().unwrap();
    assert!(rx.try_recv().is_ok());
    assert_ne!(id, p.generation);
    assert_eq!(p.status.phase, Phase::Available);
    assert_eq!(p.status.downloaded, 0);
    p.status.phase = Phase::Ready;
    assert!(p.begin_check().is_err());
    assert!(p.cancel_download().is_err());
}

#[test]
fn incomplete_install_or_incorrect_marker_is_not_managed() {
    let dir = std::env::temp_dir().join(format!("lingkong-update-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let marker = dir.join(".lingkong-installed");
    std::fs::write(&marker, CURRENT).unwrap();
    assert!(!managed_directory(&dir));
    for name in MANAGED_FILES {
        std::fs::write(dir.join(name), b"fixture").unwrap();
    }
    assert!(managed_directory(&dir));
    std::fs::write(&marker, "0.0.0").unwrap();
    assert!(!managed_directory(&dir));
    for name in MANAGED_FILES {
        std::fs::remove_file(dir.join(name)).unwrap();
    }
    std::fs::remove_file(marker).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

fn test_updater() -> (
    tauri::App<tauri::test::MockRuntime>,
    tauri_plugin_updater::Updater,
) {
    let mut context = mock_context(noop_assets());
    context.package_info_mut().version = semver::Version::new(0, 7, 0);
    context
        .config_mut()
        .plugins
        .0
        .insert("updater".to_string(), config());
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    let updater = app.updater().unwrap();
    (app, updater)
}

#[test]
fn tauri_ignores_older_releases_and_rejects_invalid_signature() {
    let (_app, updater) = test_updater();
    let mut manifest = json!({"version":"0.7.0","platforms":{"windows-x86_64":{"signature":"invalid","url":expected_asset(CURRENT)}}});
    assert!(updater.restore_update(manifest.clone()).unwrap().is_none());
    manifest["version"] = json!(CURRENT);
    let update = updater.restore_update(manifest).unwrap().unwrap();
    assert!(update.verify(b"MZ dummy").is_err());
}

// Only the release script sets this directory. Never launches the installer.
#[test]
#[ignore = "requires a locally signed release directory"]
fn verify_real_package() {
    let path = std::path::PathBuf::from(
        std::env::var_os("LINGKONG_VERIFY_DIR").expect("release directory"),
    );
    let raw: Value =
        serde_json::from_slice(&std::fs::read(path.join("latest.json")).unwrap()).unwrap();
    assert_eq!(raw["version"], CURRENT);
    let (_app, updater) = test_updater();
    let update = updater
        .restore_update(raw.clone())
        .unwrap()
        .expect("new release");
    assert!(valid_asset(
        "0.7.0",
        &update.version,
        update.download_url.as_str()
    ));
    let name = format!("LingKong-v{CURRENT}-windows-x64-setup.exe");
    assert_eq!(
        std::fs::read_to_string(path.join(format!("{name}.sig")))
            .unwrap()
            .trim(),
        update.signature
    );
    let mut bytes = std::fs::read(path.join(name)).unwrap();
    assert!(bytes.starts_with(b"MZ") && bytes.len() as u64 <= MAX_BYTES);
    update.verify(&bytes).expect("signed release");
    let mut altered = raw;
    altered["version"] = json!("999.1.0");
    let newer = updater.restore_update(altered).unwrap().unwrap();
    assert!(matches!(
        newer.verify(&bytes),
        Err(tauri_plugin_updater::Error::SignedVersionMismatch { .. })
    ));
    let mid = bytes.len() / 2;
    bytes[mid] ^= 1;
    assert!(update.verify(&bytes).is_err());
}

/// Optional post-release smoke test. The simulated client is intentionally
/// older, and never installs or launches the update.
#[tokio::test]
#[ignore = "requires this release to be latest on public GitHub"]
async fn verify_published_package() {
    let (_app, updater) = test_updater();
    let update = tokio::time::timeout(Duration::from_secs(40), updater.check())
        .await
        .expect("public manifest timed out")
        .expect("public update check")
        .expect("expected a newer release");
    assert_eq!(update.version, CURRENT);
    assert!(valid_asset(
        "0.7.0",
        &update.version,
        update.download_url.as_str()
    ));
    let client = UpdateService(Arc::new(Mutex::new(Pending::new(true))));
    let actual = client
        .download_verified(0, &update)
        .await
        .expect("public package validation");
    if let Some(dir) = std::env::var_os("LINGKONG_VERIFY_DIR") {
        let path = std::path::PathBuf::from(dir)
            .join(format!("LingKong-v{CURRENT}-windows-x64-setup.exe"));
        assert!(
            std::fs::read(path).unwrap() == actual,
            "published bytes differ"
        );
    }
}
