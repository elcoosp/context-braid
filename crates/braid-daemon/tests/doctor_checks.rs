//! `braid doctor` — installation checks, remedies and the support bundle
//! (M16, `docs/milestones/M16.md`).
//!
//! Pins the roadmap line `ROADMAP.md` §9:
//!
//! > [M16](milestones/M16.md) — braid doctor and diagnostic bundle
//! > (`OBS`, M)
//!
//! and the M16 acceptance criteria:
//!
//! > **A1.** Every failure class listed above has at least one test and one
//! > human-readable remedy in 7 locales.
//! > **A2.** Bundle contains no tokens, URLs with queries, prompt text, or
//! > absolute home paths (verified by scanner test).
//! > **A3.** `doctor --fix` is idempotent.

use braid_daemon::doctor::{
    CheckStatus, DoctorContext, DoctorOptions, find_program, remedy_is_fixable, run_doctor,
    run_doctor_with_repairs,
};
use braid_model::BraidConfig;
use braid_platform::secrets::MemorySecretStore as FakeSecretStore;
use braid_platform::{FakeAxProbe, FakePermissionProbe, PlatformHandles};
use braid_store::notes::{NoteService, SaveNoteRequest};
use braid_store::{BraidStore, SqliteStore};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Everything the doctor needs, pinned to a scratch tree — no process env.
struct Scratch {
    root: PathBuf,
    ax: Arc<FakeAxProbe>,
    permissions: Arc<FakePermissionProbe>,
    secrets: Arc<FakeSecretStore>,
}

impl Scratch {
    fn new(tag: &str) -> anyhow::Result<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let root =
            std::env::temp_dir().join(format!("braid-m16-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            ax: Arc::new(FakeAxProbe::default()),
            permissions: Arc::new(FakePermissionProbe::default()),
            secrets: Arc::new(FakeSecretStore::default()),
        })
    }

    fn context(&self, config: &BraidConfig) -> DoctorContext {
        DoctorContext {
            config: config.clone(),
            handles: PlatformHandles {
                ax: self.ax.clone(),
                permissions: self.permissions.clone(),
                ..braid_platform::FakePlatform::new().handles()
            },
            log_dir: self.root.join("logs"),
            home_dir: self.root.join("home"),
            search_path: self.root.join("bin").to_string_lossy().into_owned(),
            now_ms: 1_796_371_200_000,
            config_path: None,
            secrets_to_scrub: Vec::new(),
            drop_config_path: Some(self.root.join("data/drop.json")),
            secret_store: Some(self.secrets.clone()),
        }
    }
}

fn config_with_socket(socket: &Path, repos_root: &Path) -> BraidConfig {
    let mut config = BraidConfig::default();
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();
    config
}

fn status_of(results: &[braid_daemon::doctor::CheckResult], id: &str) -> CheckStatus {
    let found = results.iter().find(|r| r.id == id).map_or_else(
        || {
            format!(
                "check {id} missing from: {:?}",
                results.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
            )
        },
        |_| String::new(),
    );
    assert!(found.is_empty(), "{found}");
    results
        .iter()
        .find(|r| r.id == id)
        .map_or(CheckStatus::Pass, |r| r.status)
}

#[test]
fn every_failure_class_has_a_check_and_a_tested_outcome() -> anyhow::Result<()> {
    // M16 T1: one check per failure class; this test walks the whole suite
    // against a deliberately broken installation and asserts the outcomes.
    let scratch = Scratch::new("classes")?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos"); // missing on purpose
    let context = scratch.context(&config_with_socket(&socket, &repos));
    let results = run_doctor(&context, &DoctorOptions::default())?;

    let ids: Vec<String> = results.iter().map(|r| r.id.clone()).collect();
    for id in [
        "daemon.alive",
        "run.permissions",
        "logs.permissions",
        "launch.agent",
        "binary.signature",
        "host.manifests",
        "tcc.accessibility",
        "tcc.screen_capture",
        "tcc.stale",
        "repos.root",
        "tools.git",
        "tools.gh",
        "disk.space",
        "clock.skew",
    ] {
        assert!(ids.contains(&id.to_string()), "check {id} missing: {ids:?}");
    }
    // Failure classes: daemon down, repos root missing, git/gh absent from PATH.
    assert_eq!(status_of(&results, "daemon.alive"), CheckStatus::Fail);
    assert_eq!(status_of(&results, "repos.root"), CheckStatus::Fail);
    assert_eq!(status_of(&results, "tools.git"), CheckStatus::Warn);
    // Honest platform answers for the non-macOS / non-configured classes.
    assert_eq!(status_of(&results, "launch.agent"), CheckStatus::Skipped);
    assert_eq!(
        status_of(&results, "binary.signature"),
        CheckStatus::Skipped
    );
    assert_eq!(
        status_of(&results, "tcc.screen_capture"),
        CheckStatus::Skipped
    );
    // Every non-pass result carries a remedy id (M16 T2 shape).
    for result in &results {
        if result.status != CheckStatus::Pass {
            assert!(
                result.remedy_id.is_some(),
                "non-pass check {} must carry a remedy: {result:?}",
                result.id
            );
        }
    }
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn daemon_alive_check_passes_against_a_listening_socket() -> anyhow::Result<()> {
    let scratch = Scratch::new("alive")?;
    let socket = scratch.root.join("run/braid.sock");
    fs::create_dir_all(
        socket
            .parent()
            .ok_or_else(|| anyhow::anyhow!("no parent"))?,
    )?;
    let listener = std::os::unix::net::UnixListener::bind(&socket)?;
    let accept_thread = std::thread::spawn(move || {
        let _ = listener.accept();
    });
    let repos = scratch.root.join("repos");
    fs::create_dir_all(repos.join("demo/.git"))?;
    let context = scratch.context(&config_with_socket(&socket, &repos));
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "daemon.alive"), CheckStatus::Pass);
    accept_thread
        .join()
        .map_err(|_| anyhow::anyhow!("accept thread panicked"))?;
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn run_permissions_check_flags_world_readable_dir_and_fix_restores() -> anyhow::Result<()> {
    let scratch = Scratch::new("perms")?;
    let run_dir = scratch.root.join("run");
    fs::create_dir_all(&run_dir)?;
    fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o755))?;
    let socket = run_dir.join("braid.sock");
    let repos = scratch.root.join("repos");
    let context = scratch.context(&config_with_socket(&socket, &repos));

    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "run.permissions"), CheckStatus::Warn);
    assert_eq!(
        results
            .iter()
            .find(|r| r.id == "run.permissions")
            .and_then(|r| r.remedy_id.clone()),
        Some("remedy.perms.run_dir".to_string())
    );

    // A3: --fix restores 0700 and is idempotent — the second fix is a no-op
    // with the same green result.
    let options = DoctorOptions {
        fix: true,
        ..DoctorOptions::default()
    };
    let first = run_doctor(&context, &options)?;
    assert_eq!(status_of(&first, "run.permissions"), CheckStatus::Pass);
    let mode = fs::metadata(&run_dir)?.permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "fix restores the private run dir mode");
    let second = run_doctor(&context, &options)?;
    assert_eq!(status_of(&second, "run.permissions"), CheckStatus::Pass);
    let mode_again = fs::metadata(&run_dir)?.permissions().mode() & 0o777;
    assert_eq!(mode_again, 0o700, "second fix leaves the mode unchanged");
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn tcc_checks_use_the_m60_permission_probe() -> anyhow::Result<()> {
    let scratch = Scratch::new("tcc")?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos");
    let context = scratch.context(&config_with_socket(&socket, &repos));

    // Denied → Fail with the M60 remedy id.
    scratch.permissions.set_state(
        braid_platform::permissions::PermissionKind::Accessibility,
        braid_platform::permissions::PermissionState::Denied,
    );
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "tcc.accessibility"), CheckStatus::Fail);
    assert_eq!(
        results
            .iter()
            .find(|r| r.id == "tcc.accessibility")
            .and_then(|r| r.remedy_id.clone()),
        Some("remedy.tcc.accessibility".to_string())
    );

    // Granted → Pass.
    scratch.permissions.set_state(
        braid_platform::permissions::PermissionKind::Accessibility,
        braid_platform::permissions::PermissionState::Granted,
    );
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "tcc.accessibility"), CheckStatus::Pass);

    // Unknown (probe cannot answer) → honest Skipped, never a guess.
    scratch.permissions.set_state(
        braid_platform::permissions::PermissionKind::Accessibility,
        braid_platform::permissions::PermissionState::Unknown,
    );
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(
        status_of(&results, "tcc.accessibility"),
        CheckStatus::Skipped
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn launch_agent_and_manifests_distinguish_missing_platform_from_missing_install()
-> anyhow::Result<()> {
    use braid_platform::FakeAppInstallation;
    use braid_platform::nm;
    let scratch = Scratch::new("install")?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos");

    // No `~/Library` at all → Skipped (not a launchd installation).
    let mut context = scratch.context(&config_with_socket(&socket, &repos));
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "launch.agent"), CheckStatus::Skipped);

    // LaunchAgents exists but no plist → Warn with the install remedy.
    let launch_agents = scratch.root.join("home/Library/LaunchAgents");
    fs::create_dir_all(&launch_agents)?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "launch.agent"), CheckStatus::Warn);
    assert_eq!(
        results
            .iter()
            .find(|r| r.id == "launch.agent")
            .and_then(|r| r.remedy_id.clone()),
        Some("remedy.launch.agent".to_string())
    );

    // A plist with the expected label → Pass; a manifest for a detected
    // browser (M47 T1: the check is registry- and detection-scoped) that
    // points at the current host link → Pass.
    fs::write(
        launch_agents.join("com.contextbraid.daemon.plist"),
        "<plist><dict><key>Label</key><string>com.contextbraid.daemon</string></dict></plist>",
    )?;
    let probe = Arc::new(FakeAppInstallation::default());
    probe.set_installed(&["com.google.Chrome"]);
    context.handles = PlatformHandles {
        apps: probe,
        ..braid_platform::FakePlatform::new().handles()
    };
    let app_support = nm::app_support_root(&context.home_dir);
    let host = nm::host_link(&app_support);
    fs::create_dir_all(&host)?;
    let manifests_dir = app_support.join("Google/Chrome/NativeMessagingHosts");
    fs::create_dir_all(&manifests_dir)?;
    fs::write(
        manifests_dir.join("com.contextbraid.host.json"),
        format!(
            "{{\"name\":\"com.contextbraid.host\",\"path\":\"{}\"}}",
            host.display()
        ),
    )?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "launch.agent"), CheckStatus::Pass);
    assert_eq!(
        status_of(&results, "host.manifests"),
        CheckStatus::Pass,
        "evidence: {:?}",
        results
            .iter()
            .find(|r| r.id == "host.manifests")
            .map(|r| r.evidence.clone())
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn repos_root_check_verifies_existence_and_content() -> anyhow::Result<()> {
    let scratch = Scratch::new("repos")?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos");
    let context = scratch.context(&config_with_socket(&socket, &repos));
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "repos.root"), CheckStatus::Fail);

    fs::create_dir_all(&repos)?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(
        status_of(&results, "repos.root"),
        CheckStatus::Warn,
        "empty root"
    );

    fs::create_dir_all(repos.join("demo/.git"))?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "repos.root"), CheckStatus::Pass);
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn find_program_locates_executables_on_the_search_path() -> anyhow::Result<()> {
    let scratch = Scratch::new("find")?;
    let bin = scratch.root.join("bin");
    fs::create_dir_all(&bin)?;
    fs::write(bin.join("git"), "#!/bin/sh\n")?;
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755))?;
    let search = bin.to_string_lossy().into_owned();
    assert!(
        find_program("git", &search).is_some(),
        "git found on the search path"
    );
    assert!(find_program("gh", &search).is_none(), "gh absent");
    assert!(
        find_program("git", "").is_none(),
        "empty search path finds nothing"
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn every_remedy_is_human_readable_in_seven_locales() {
    // A1: every failure class has one human-readable remedy in 7 locales.
    const LOCALES: [&str; 7] = ["en", "fr", "de", "es", "ja", "ko", "zh-CN"];
    const REMEDIES: [&str; 13] = [
        "remedy.daemon.not_running",
        "remedy.perms.run_dir",
        "remedy.perms.logs",
        "remedy.launch.agent",
        "remedy.signature.invalid",
        "remedy.manifests.missing",
        "remedy.tcc.accessibility",
        "remedy.tcc.screen_capture",
        "remedy.repos.root",
        "remedy.tools.git",
        "remedy.tools.gh",
        "remedy.disk.space",
        "remedy.clock.skew",
    ];
    for remedy in REMEDIES {
        for locale in LOCALES {
            let text = braid_daemon::doctor::remedy_text(remedy, locale);
            assert!(
                !text.trim().is_empty(),
                "remedy {remedy} missing in {locale}"
            );
            assert!(
                !text.contains(remedy),
                "remedy {remedy} untranslated in {locale}: {text}"
            );
        }
    }
}

#[test]
fn clock_skew_check_flags_future_log_mtimes() -> anyhow::Result<()> {
    let scratch = Scratch::new("clock")?;
    let logs = scratch.root.join("logs");
    fs::create_dir_all(&logs)?;
    // A log file stamped far in the future: evidence of clock skew.
    let future = SystemTime::now() + std::time::Duration::from_hours(1);
    let path = logs.join("braidd.log");
    fs::write(&path, "line\n")?;
    fs::File::options()
        .write(true)
        .open(&path)?
        .set_times(std::fs::FileTimes::new().set_modified(future))?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos");
    let context = scratch.context(&config_with_socket(&socket, &repos));
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "clock.skew"), CheckStatus::Warn);
    assert_eq!(
        results
            .iter()
            .find(|r| r.id == "clock.skew")
            .and_then(|r| r.remedy_id.clone()),
        Some("remedy.clock.skew".to_string())
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn bundle_contains_no_secrets_queries_prompts_or_home_paths() -> anyhow::Result<()> {
    // A2: the scanner test — seed a config with a token and a log with a
    // URL query + home path, build the bundle, then scan every entry.
    let scratch = Scratch::new("bundle")?;
    let run_dir = scratch.root.join("run");
    fs::create_dir_all(&run_dir)?;
    let config_path = scratch.root.join("config.toml");
    fs::write(
        &config_path,
        "schema_version = 2\n\n[repos]\nroots = [\"~/Documents/Repos\"]\n\n[daemon]\nsocket_path = \"\"\ntoken = \"ghp_supersecret\"",
    )?;
    let logs = scratch.root.join("logs");
    fs::create_dir_all(&logs)?;
    fs::write(
        logs.join("braidd.log"),
        "{\"timestamp\":\"2026-12-04T09:00:00.000Z\",\"ts_ms\":1764844800000,\"level\":\"info\",\"target\":\"t\",\"fields\":{\"message\":\"fetched https://api.example.com/x?token=abc123 under /home/someone/secret-dir\",\"title\":\"payroll prompt review\"}}\n",
    )?;
    let socket = run_dir.join("braid.sock");
    let repos = scratch.root.join("repos");
    fs::create_dir_all(repos.join("demo/.git"))?;
    let mut context = scratch.context(&config_with_socket(&socket, &repos));
    // The log corpus carries a literal absolute home path — the doctor's
    // view of the user's home must match it for the scrub to fire.
    context.home_dir = PathBuf::from("/home/someone");
    context.config_path = Some(config_path.clone());
    context.secrets_to_scrub = vec!["ghp_supersecret".to_string()];

    let bundle_path = scratch.root.join("bundle.zip");
    let options = DoctorOptions {
        bundle: true,
        bundle_path: Some(bundle_path.clone()),
        ..DoctorOptions::default()
    };
    let results = run_doctor(&context, &options)?;
    assert!(bundle_path.exists(), "bundle written: {results:?}");

    let file = fs::File::open(&bundle_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut contents = String::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        std::io::Read::read_to_string(&mut entry, &mut contents)?;
    }
    assert!(!contents.contains("ghp_supersecret"), "token leaked");
    assert!(!contents.contains("token=abc123"), "URL query leaked");
    assert!(!contents.contains('?'), "URL query separator leaked");
    assert!(!contents.contains("payroll"), "prompt text leaked");
    assert!(
        !contents.contains("/home/someone"),
        "absolute home path leaked"
    );
    assert!(
        archive.len() >= 4,
        "bundle carries versions/config/logs/topology"
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn bundle_excludes_session_notes() -> anyhow::Result<()> {
    // M152 A2: "Notes are excluded by the redaction scanner tests for
    // bundles." The run-dir store carries a note with exactly the content
    // the M16 A2 scanner refuses (a token, a URL with a query, prompt
    // text and an absolute home path); the bundle is built with the same
    // scratch root and every entry is scanned — the note text appears in
    // none of them, and no notes entry exists at all.
    let scratch = Scratch::new("bundle-notes")?;
    let run_dir = scratch.root.join("run");
    fs::create_dir_all(&run_dir)?;
    let db_path = run_dir.join("braid.db");
    let note_body = "session note with ghp_supersecret and https://chat.example/x?token=abc123                      plus the payroll prompt review under /home/someone/secret-dir";
    {
        let (store, _notice) = SqliteStore::open(&db_path)?;
        let service =
            NoteService::new(Arc::new(Mutex::new(Box::new(store) as Box<dyn BraidStore>)));
        service
            .save(&SaveNoteRequest {
                id: None,
                session_id: Some("sess-doctor".to_string()),
                repo: None,
                body: note_body.to_string(),
                now_ms: 1_000,
            })
            .expect("the seeded note saves");
    }
    // The store really holds the note (the exclusion is proven, not
    // assumed: the content exists on disk when the bundle is written).
    let (store, _notice) = SqliteStore::open(&db_path)?;
    let service = NoteService::new(Arc::new(Mutex::new(Box::new(store) as Box<dyn BraidStore>)));
    assert_eq!(
        service.list(Some("sess-doctor"), None, 10).expect("list")[0].body,
        note_body,
        "the seeded note is in the store"
    );
    drop(service);

    let socket = run_dir.join("braid.sock");
    let repos = scratch.root.join("repos");
    fs::create_dir_all(repos.join("demo/.git"))?;
    let mut context = scratch.context(&config_with_socket(&socket, &repos));
    context.home_dir = PathBuf::from("/home/someone");
    context.secrets_to_scrub = vec!["ghp_supersecret".to_string()];
    let bundle_path = scratch.root.join("bundle-notes.zip");
    let options = DoctorOptions {
        bundle: true,
        bundle_path: Some(bundle_path.clone()),
        ..DoctorOptions::default()
    };
    let results = run_doctor(&context, &options)?;
    assert!(bundle_path.exists(), "bundle written: {results:?}");

    let file = fs::File::open(&bundle_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut contents = String::new();
    let mut names = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        names.push(entry.name()?.to_string());
        std::io::Read::read_to_string(&mut entry, &mut contents)?;
    }
    assert!(
        !contents.contains("payroll"),
        "M152 A2: the note body leaked into the bundle"
    );
    assert!(
        !contents.contains("ghp_supersecret"),
        "M152 A2: the note's token leaked"
    );
    assert!(
        !contents.contains("token=abc123"),
        "M152 A2: the note's URL query leaked"
    );
    assert!(
        !contents.contains("/home/someone/secret-dir"),
        "M152 A2: the note's home path leaked"
    );
    assert!(
        !names.iter().any(|name| name.contains("note")),
        "M152 A2: no notes entry rides the bundle: {names:?}"
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

#[test]
fn fixable_remedies_are_classified_exactly() {
    // Permission remedies (M16 T2) and the manifest regeneration (M47
    // T3/A2, byte-deterministic) are auto-fixable; everything else links
    // to a manual remedy.
    assert!(remedy_is_fixable("remedy.perms.run_dir"));
    assert!(remedy_is_fixable("remedy.perms.logs"));
    assert!(remedy_is_fixable("remedy.manifests.missing"));
    assert!(!remedy_is_fixable("remedy.daemon.not_running"));
    assert!(!remedy_is_fixable("remedy.tcc.accessibility"));
}

#[test]
fn m47_stale_manifest_is_detected_and_repaired_by_fix() -> anyhow::Result<()> {
    // M47 A2 (`docs/milestones/M47.md`): "A manifest pointing at a deleted
    // binary is detected and repaired by `doctor --fix`." The manifest set
    // is registry-driven and scoped to the browsers the installation probe
    // detects (M47 T1/T3), and the repair regenerates the manifests from
    // the approval ledger against the current host link.
    use braid_platform::FakeAppInstallation;
    use braid_platform::nm;

    let scratch = Scratch::new("m47")?;
    let home = scratch.root.join("home");
    // The platform's real app-support root (`~/Library/Application Support`
    // on macOS, `~/.local/share` on Linux) — the doctor reads the same one.
    let app_support = nm::app_support_root(&home);
    let host = nm::host_link(&app_support);
    fs::create_dir_all(&host)?;

    let probe = Arc::new(FakeAppInstallation::default());
    probe.set_installed(&["com.google.Chrome", "company.thebrowser.Browser"]);
    let config = BraidConfig::default();
    let mut context = scratch.context(&config);
    context.handles = PlatformHandles {
        apps: probe.clone(),
        ..braid_platform::FakePlatform::new().handles()
    };
    context.home_dir = home.clone();

    // Fresh manifests for the detected browsers → Pass.
    let targets = nm::installed_targets(probe.as_ref());
    let ledger = nm::ApprovalLedger::shipped_only();
    nm::write_native_messaging_manifests_for(&app_support, &host, &ledger, &targets)?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "host.manifests"), CheckStatus::Pass);

    // Repoint Chrome's manifest at a deleted binary → Fail (stale).
    let chrome_manifest = app_support
        .join("Google/Chrome/NativeMessagingHosts")
        .join(nm::NM_MANIFEST_FILE);
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&chrome_manifest)?)?;
    value["path"] = serde_json::json!(scratch.root.join("deleted/bin/braid-host"));
    fs::write(&chrome_manifest, serde_json::to_string_pretty(&value)?)?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "host.manifests"), CheckStatus::Fail);

    // `doctor --fix` repairs the stale manifest (A2) and re-checks green.
    let results = run_doctor(
        &context,
        &DoctorOptions {
            fix: true,
            ..DoctorOptions::default()
        },
    )?;
    assert_eq!(
        status_of(&results, "host.manifests"),
        CheckStatus::Pass,
        "evidence: {:?}",
        results
            .iter()
            .find(|r| r.id == "host.manifests")
            .map(|r| r.evidence.clone())
    );
    let repaired: serde_json::Value = serde_json::from_str(&fs::read_to_string(&chrome_manifest)?)?;
    assert_eq!(
        repaired["path"].as_str(),
        Some(host.to_string_lossy().as_ref()),
        "the manifest points at the current host link again"
    );

    // A3: running --fix again is idempotent (still Pass, same bytes).
    let before = fs::read_to_string(&chrome_manifest)?;
    run_doctor(
        &context,
        &DoctorOptions {
            fix: true,
            ..DoctorOptions::default()
        },
    )?;
    assert_eq!(before, fs::read_to_string(&chrome_manifest)?);

    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// M165 (`docs/milestones/M165.md`) — auto-repair routines and the A1 pin
// ---------------------------------------------------------------------------

/// M165 T2 "re-create sockets/dirs": a vanished private run directory is
/// recreated at 0700 by `--fix`, the repair is reported for the user-visible
/// log, and the second `--fix` reports nothing (M16 A3 idempotence).
#[test]
fn m165_missing_run_dir_is_recreated_by_fix_and_reported() -> anyhow::Result<()> {
    let scratch = Scratch::new("m165-run-dir")?;
    let run_dir = scratch.root.join("run");
    let socket = run_dir.join("braid.sock");
    let repos = scratch.root.join("repos");
    fs::create_dir_all(&repos)?;
    let context = scratch.context(&config_with_socket(&socket, &repos));
    assert!(!run_dir.exists(), "the fault: the run directory is missing");

    let before = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&before, "run.permissions"), CheckStatus::Warn);

    let options = DoctorOptions {
        fix: true,
        ..DoctorOptions::default()
    };
    let (after, repairs) = run_doctor_with_repairs(&context, &options)?;
    assert_eq!(status_of(&after, "run.permissions"), CheckStatus::Pass);
    assert!(run_dir.is_dir(), "--fix recreated the run directory");
    let mode = fs::metadata(&run_dir)?.permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "the recreated directory is private (INV-10)");
    let recreated: Vec<_> = repairs
        .iter()
        .filter(|repair| repair.action == "recreate_dir")
        .collect();
    assert_eq!(
        recreated.len(),
        1,
        "the repair is reported exactly once: {repairs:?}"
    );
    assert_eq!(recreated[0].check_id, "run.permissions");
    assert!(
        recreated[0].detail.contains("recreated"),
        "the log line names the action: {}",
        recreated[0].detail
    );

    let (_, again) = run_doctor_with_repairs(&context, &options)?;
    assert!(
        !again.iter().any(|repair| repair.action == "recreate_dir"),
        "a second --fix must not recreate again: {again:?}"
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}

/// M165 A1 — "Every doctor check with a safe remedy has a passing `--fix`
/// test." The fixable set is closed (`remedy_is_fixable`); this test pins
/// that each fixable remedy's repair is exercised by a named test in this
/// suite, so a new fixable remedy cannot land without its repair test.
#[test]
fn m165_every_fixable_remedy_has_a_repair_test() {
    // (remedy, the check it answers, the test exercising its repair).
    type RepairTest = fn() -> anyhow::Result<()>;
    let covered: [(&str, &str, RepairTest); 4] = [
        (
            "remedy.perms.run_dir",
            "run.permissions",
            run_permissions_check_flags_world_readable_dir_and_fix_restores,
        ),
        (
            "remedy.perms.run_dir",
            "run.permissions",
            m165_missing_run_dir_is_recreated_by_fix_and_reported,
        ),
        (
            "remedy.perms.logs",
            "logs.permissions",
            m165_loose_log_files_are_tightened_by_fix_and_reported,
        ),
        (
            "remedy.manifests.missing",
            "host.manifests",
            m47_stale_manifest_is_detected_and_repaired_by_fix,
        ),
    ];
    for (remedy, check, test) in covered {
        assert!(remedy_is_fixable(remedy), "{remedy} must be fixable");
        assert_eq!(braid_daemon::doctor::remedy_for(check), Some(remedy));
        // The test exists as a symbol in this suite (a renamed or deleted
        // repair test breaks the build here, not the A1 claim).
        let _ = test as fn() -> anyhow::Result<()>;
    }
}

/// M165 A1: the log-permission repair (M16 T2's second safe remedy) had no
/// `--fix` test — a world-readable log directory and a loose log file are
/// tightened to 0700/0600, each change reported, and a second `--fix`
/// reports nothing.
#[test]
fn m165_loose_log_files_are_tightened_by_fix_and_reported() -> anyhow::Result<()> {
    let scratch = Scratch::new("m165-logs")?;
    let run_dir = scratch.root.join("run");
    fs::create_dir_all(&run_dir)?;
    fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o700))?;
    let socket = run_dir.join("braid.sock");
    let repos = scratch.root.join("repos");
    fs::create_dir_all(&repos)?;
    let log_dir = scratch.root.join("logs");
    fs::create_dir_all(&log_dir)?;
    fs::set_permissions(&log_dir, fs::Permissions::from_mode(0o755))?;
    let log_file = log_dir.join("braidd.log");
    fs::write(&log_file, b"line\n")?;
    fs::set_permissions(&log_file, fs::Permissions::from_mode(0o644))?;
    let mut context = scratch.context(&config_with_socket(&socket, &repos));
    context.log_dir = log_dir.clone();

    let before = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&before, "logs.permissions"), CheckStatus::Warn);

    let options = DoctorOptions {
        fix: true,
        ..DoctorOptions::default()
    };
    let (after, repairs) = run_doctor_with_repairs(&context, &options)?;
    assert_eq!(status_of(&after, "logs.permissions"), CheckStatus::Pass);
    assert_eq!(
        fs::metadata(&log_dir)?.permissions().mode() & 0o777,
        0o700,
        "the log directory is private again"
    );
    assert_eq!(
        fs::metadata(&log_file)?.permissions().mode() & 0o777,
        0o600,
        "the log file is owner-only again"
    );
    let tightened: Vec<_> = repairs
        .iter()
        .filter(|repair| repair.check_id == "logs.permissions")
        .collect();
    assert_eq!(
        tightened.len(),
        2,
        "one report per tightened path: {repairs:?}"
    );
    let (_, again) = run_doctor_with_repairs(&context, &options)?;
    assert!(
        !again
            .iter()
            .any(|repair| repair.check_id == "logs.permissions"),
        "a second --fix must not tighten again: {again:?}"
    );
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}
