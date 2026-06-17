use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::tempdir;

fn bgmctl() -> Command {
    Command::cargo_bin("bgmctl").unwrap()
}

// ── Basic CLI structure ──────────────────────────────────────

#[test]
fn test_help_exits_zero() {
    bgmctl().arg("--help").assert().success();
}

#[test]
fn test_start_is_recognized() {
    // Global opts before subcommand; config missing → exit 1
    bgmctl()
        .args(["--config", "/nonexistent/config.toml", "start"])
        .assert()
        .failure()
        .code(1);
}

#[test]
fn test_unknown_subcommand_exits_nonzero() {
    bgmctl()
        .arg("unknown-command-xyz")
        .assert()
        .failure();
}

// ── start / stop with missing config ────────────────────────

#[test]
fn test_start_missing_config_exits_1() {
    bgmctl()
        .args(["--config", "/nonexistent/config.toml", "start"])
        .assert()
        .failure()
        .code(1);
}

#[test]
fn test_stop_missing_config_exits_1() {
    bgmctl()
        .args(["--config", "/nonexistent/config.toml", "stop"])
        .assert()
        .failure()
        .code(1);
}

// ── start with missing token ─────────────────────────────────

#[test]
fn test_start_missing_token_exits_3() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let token_path = dir.path().join("nonexistent-token.json");

    std::fs::write(
        &config_path,
        r#"[spotify]
client_id = "abc"
device_name = "dev"
[playback]
playlist_uri = "spotify:playlist:x"
volume_percent = 35
"#,
    )
    .unwrap();

    bgmctl()
        .args([
            "--config",
            config_path.to_str().unwrap(),
            "--token",
            token_path.to_str().unwrap(),
            "start",
        ])
        .assert()
        .failure()
        .code(3);
}

// ── auth login --help ─────────────────────────────────────────

#[test]
fn test_auth_login_help() {
    bgmctl()
        .args(["auth", "login", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("login"));
}

// ── systemd install without root ─────────────────────────────

#[test]
#[cfg(unix)]
fn test_systemd_install_not_root() {
    // This test only makes sense when not running as root
    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    std::fs::write(
        &config_path,
        r#"[spotify]
client_id = "abc"
device_name = "dev"
[playback]
playlist_uri = "spotify:playlist:x"
volume_percent = 35
"#,
    )
    .unwrap();

    bgmctl()
        .args([
            "--config",
            config_path.to_str().unwrap(),
            "systemd",
            "install",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("root"));
}
