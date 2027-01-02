use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::support::{
    Outcome, combined, exists, private_dir, read_text, script, temp_dir, write_file,
};

const ARCHIVE: &str = "logs/archive/bot-2026-06-20.log.tar.gz";

const DISK_FILLS_AFTER_A_SHORT_WRITE: &str = r"import errno
import os

real_write = os.write
written = []


def write(fd, data):
    if written:
        raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))
    written.append(fd)
    return real_write(fd, data[: len(data) // 2])


os.write = write
";

const HALF_WRITES_WITH_A_LATE_LINE: &str = r#"import os

real_write = os.write
late = [b"late-line\n"]


def write(fd, data):
    if late:
        with open(os.environ["ROLLUP_TEST_LOG"], "ab") as log:
            log.write(late.pop())
    return real_write(fd, data[: (len(data) + 1) // 2])


os.write = write
"#;

const DISK_FILLS_DURING_THE_TAIL_REWRITE: &str = r#"import errno
import os

real_write = os.write
calls = []


def write(fd, data):
    calls.append(fd)
    if len(calls) == 1:
        with open(os.environ["ROLLUP_TEST_LOG"], "ab") as log:
            log.write(b"late-line\n")
        return real_write(fd, data)
    if len(calls) == 2:
        return real_write(fd, data)
    if len(calls) == 3:
        return real_write(fd, data[: len(data) // 2])
    raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))


os.write = write
"#;

const KILLED_AFTER_TRUNCATION: &str = r"import os
import signal

real_ftruncate = os.ftruncate


def ftruncate(fd, length):
    real_ftruncate(fd, length)
    os.kill(os.getpid(), signal.SIGKILL)


os.ftruncate = ftruncate
";

fn rollup_command(dir: &Path) -> Command {
    let mut command = Command::new("bash");
    command
        .arg(script("scripts/logs/daily-rollup-logs.sh"))
        .arg("once")
        .env("LOG_ROOT", dir.join("logs"))
        .env("LOG_ROLLUP_STATE_DIR", dir.join("state"))
        .env("LOG_ROLLUP_DATE", "2026-06-20")
        .env("LOG_ROLLUP_FILES", "*.log");
    command
}

fn rollup(dir: &Path) -> Outcome {
    combined(rollup_command(dir))
}

fn rollup_with_patched_writes(dir: &Path, log: &Path, patch: &str) -> Outcome {
    write_file(&dir.join("python/sitecustomize.py"), patch, 0o600);
    let mut command = rollup_command(dir);
    command
        .env("PYTHONPATH", dir.join("python"))
        .env("ROLLUP_TEST_LOG", log);
    combined(command)
}

fn archived_text(archive: &Path) -> String {
    let mut command = Command::new("tar");
    command.arg("-xzOf").arg(archive);
    combined(command).output
}

fn staging_dirs(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir.join("state"))
        .expect("state directory")
        .map(|entry| entry.expect("state entry").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("stage-"))
        })
        .collect()
}

fn assert_snapshot_survives_failure_after_truncation(patch: &str, remaining_log: &str) {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    let content = "0123456789\n".repeat(20);
    write_file(&log, &content, 0o600);
    let outcome = rollup_with_patched_writes(dir.path(), &log, patch);
    assert_eq!(read_text(&log), remaining_log);
    assert_staging_reported(dir.path(), &outcome, &content);
    if !remaining_log.is_empty() {
        let staged = staging_dirs(dir.path());
        assert_eq!(read_text(&staged[0].join("bot.log.tail")), "late-line\n");
    }
}

fn assert_staging_reported(dir: &Path, outcome: &Outcome, content: &str) {
    assert!(!outcome.ok(), "{}", outcome.output);
    assert!(!exists(&dir.join(ARCHIVE)));
    let staging = staging_dirs(dir);
    assert_eq!(staging.len(), 1, "{}", outcome.output);
    assert_eq!(read_text(&staging[0].join("bot.log")), content);
    assert!(
        outcome.contains(&format!("preserved staging at {}", staging[0].display())),
        "{}",
        outcome.output
    );
}

#[test]
fn rollup_keeps_long_lived_writer_visible() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot-chatbotrs.log");
    fs::create_dir_all(dir.path().join("logs/archive")).expect("archive dir");
    write_file(&log, "before-rollup\n", 0o600);
    let mut held = OpenOptions::new().append(true).open(&log).expect("held fd");
    held.write_all(b"held-before\n").expect("held before");
    let outcome = rollup(dir.path());
    assert!(outcome.ok(), "{}", outcome.output);
    held.write_all(b"held-after\n").expect("held after");
    assert!(read_text(&log).contains("held-after\n"));
    assert!(exists(
        &dir.path()
            .join("logs/archive/bot-chatbotrs-2026-06-20.log.tar.gz")
    ));
}

#[test]
fn rollup_refuses_hard_linked_log() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    let alias = dir.path().join("bot-hardlink.log");
    write_file(&log, "preserve-me\n", 0o600);
    fs::hard_link(&log, &alias).expect("hard link");
    let outcome = rollup(dir.path());
    assert!(
        !outcome.ok(),
        "accepted hard-linked log:\n{}",
        outcome.output
    );
    for path in [&log, &alias] {
        assert_eq!(read_text(path), "preserve-me\n");
    }
}

#[test]
fn rollup_leaves_symlink_target_untouched() {
    let dir = temp_dir();
    fs::create_dir_all(dir.path().join("logs/archive")).expect("archive dir");
    let regular = dir.path().join("logs/real-service.log");
    write_file(&regular, "real log line\n", 0o600);
    let target = dir.path().join("outside-target.log");
    write_file(&target, "sensitive-target-must-survive\n", 0o600);
    std::os::unix::fs::symlink(&target, dir.path().join("logs/evil-service.log")).expect("symlink");
    let outcome = rollup(dir.path());
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(read_text(&target), "sensitive-target-must-survive\n");
    assert_eq!(read_text(&regular), "");
}

#[test]
fn rollup_archives_dash_prefixed_log() {
    let dir = temp_dir();
    fs::create_dir_all(dir.path().join("logs/archive")).expect("archive dir");
    let log = dir.path().join("logs/--service.log");
    write_file(&log, "dash log line\n", 0o600);
    let outcome = rollup(dir.path());
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(read_text(&log), "");
    assert!(exists(
        &dir.path()
            .join("logs/archive/--service-2026-06-20.log.tar.gz")
    ));
}

#[test]
fn rollup_runs_after_a_killed_run_left_its_lock_directory() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    write_file(&log, "line\n", 0o600);
    private_dir(&dir.path().join("state/lock"));
    let outcome = rollup(dir.path());
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(read_text(&log), "");
    assert_eq!(archived_text(&dir.path().join(ARCHIVE)), "line\n");
}

#[test]
fn rollup_is_refused_while_another_run_holds_the_lock() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    write_file(&log, "line\n", 0o600);
    let lock = dir.path().join("state/lock");
    private_dir(&lock);
    let held = File::open(&lock).expect("open lock directory");
    held.lock().expect("hold lock");
    let outcome = rollup(dir.path());
    assert!(!outcome.ok(), "{}", outcome.output);
    assert!(outcome.contains("already running"), "{}", outcome.output);
    assert_eq!(read_text(&log), "line\n");
}

#[test]
fn rollup_holds_the_writer_lock_until_the_log_is_truncated() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    write_file(&log, "before\n", 0o600);
    let patch = r#"import fcntl
import os

truncate = os.ftruncate

def check_lock(fd, length):
    with open(os.environ["ROLLUP_TEST_LOG"], "ab") as writer:
        try:
            fcntl.flock(writer, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            return truncate(fd, length)
        writer.write(b"lost-line\n")
        raise AssertionError("writer can append before truncate")

os.ftruncate = check_lock
"#;
    let outcome = rollup_with_patched_writes(dir.path(), &log, patch);
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(archived_text(&dir.path().join(ARCHIVE)), "before\n");
    assert_eq!(read_text(&log), "");
}

#[test]
fn rollup_keeps_the_log_when_the_snapshot_runs_out_of_space() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    let content = "0123456789\n".repeat(20);
    write_file(&log, &content, 0o600);
    let outcome = rollup_with_patched_writes(dir.path(), &log, DISK_FILLS_AFTER_A_SHORT_WRITE);
    assert!(!outcome.ok(), "{}", outcome.output);
    assert_eq!(read_text(&log), content);
    assert!(!exists(&dir.path().join(ARCHIVE)));
    assert!(
        staging_dirs(dir.path()).is_empty(),
        "partial snapshot kept although the log is intact"
    );
}

#[test]
fn rollup_preserves_the_snapshot_when_the_tail_rewrite_runs_out_of_space() {
    assert_snapshot_survives_failure_after_truncation(DISK_FILLS_DURING_THE_TAIL_REWRITE, "late-");
}

#[test]
fn rollup_preserves_the_snapshot_when_killed_after_truncation() {
    assert_snapshot_survives_failure_after_truncation(KILLED_AFTER_TRUNCATION, "");
}

#[test]
fn rollup_preserves_the_snapshot_when_compression_fails() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    write_file(&log, "line\n", 0o600);
    write_file(&dir.path().join("bin/tar"), "#!/bin/sh\nexit 2\n", 0o700);
    let mut command = rollup_command(dir.path());
    let path = std::env::var("PATH").expect("PATH");
    command.env(
        "PATH",
        format!("{}:{path}", dir.path().join("bin").display()),
    );
    let outcome = combined(command);
    assert_eq!(read_text(&log), "");
    assert_staging_reported(dir.path(), &outcome, "line\n");
}

#[test]
fn rollup_loses_nothing_when_writes_are_short() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    let content = "0123456789\n".repeat(20);
    write_file(&log, &content, 0o600);
    let outcome = rollup_with_patched_writes(dir.path(), &log, HALF_WRITES_WITH_A_LATE_LINE);
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(archived_text(&dir.path().join(ARCHIVE)), content);
    assert_eq!(read_text(&log), "late-line\n");
}

#[test]
fn rollup_keeps_lines_written_while_the_tail_is_being_saved() {
    let dir = temp_dir();
    let log = dir.path().join("logs/bot.log");
    write_file(&log, "before\n", 0o600);
    let patch = r#"import os

real_fsync = os.fsync
late = [b"third\n", b"second\n", b"first\n"]


def fsync(fd):
    real_fsync(fd)
    if late:
        with open(os.environ["ROLLUP_TEST_LOG"], "ab") as log:
            log.write(late.pop())


os.fsync = fsync
"#;
    let outcome = rollup_with_patched_writes(dir.path(), &log, patch);
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(archived_text(&dir.path().join(ARCHIVE)), "before\n");
    assert_eq!(read_text(&log), "first\nsecond\nthird\n");
}
