use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use chatbot_platform::errorchain::Chain;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

const WORK: &str = "/work";
const RECEIPT_LIMIT: u64 = 64 << 10;
const MAX_PID: u64 = 1 << 22;

fn read_fixture(root: &Path, name: &str) -> Option<Vec<u8>> {
    if name.contains('/') || name == ".." {
        return None;
    }
    let mut data = Vec::new();
    File::open(root.join(name))
        .ok()?
        .take(RECEIPT_LIMIT + 1)
        .read_to_end(&mut data)
        .ok()?;
    (u64::try_from(data.len()).ok()? <= RECEIPT_LIMIT).then_some(data)
}

fn identity_pair(name: &str) -> Result<(u64, u64), String> {
    let data = read_fixture(Path::new(WORK), name)
        .ok_or_else(|| "fixture identity receipt unavailable".to_owned())?;
    let text = String::from_utf8_lossy(&data);
    let mut fields = text.split_ascii_whitespace().map(str::parse::<u64>);
    match (fields.next(), fields.next()) {
        (Some(Ok(first)), Some(Ok(second))) if first != 0 && second != 0 => Ok((first, second)),
        _ => Err("fixture identity receipt invalid".to_owned()),
    }
}

fn verify(writer: &str, pid: u64, ticks: u64) -> Result<(), String> {
    let proc = Path::new("/proc").join(pid.to_string());
    let stat = read_fixture(&proc, "stat")
        .ok_or_else(|| "fixture incumbent process stat unavailable".to_owned())?;
    let stat = String::from_utf8_lossy(&stat);
    let started = stat
        .rsplit_once(") ")
        .and_then(|(_, rest)| rest.split_ascii_whitespace().nth(19).map(str::to_owned));
    if started.as_deref() != Some(ticks.to_string().as_str()) {
        return Err("fixture incumbent generation changed".to_owned());
    }
    let (device, inode) = identity_pair(&format!("{writer}.executable"))?;
    let executable = std::fs::metadata(proc.join("exe"));
    if !executable.is_ok_and(|metadata| metadata.dev() == device && metadata.ino() == inode) {
        return Err("fixture incumbent executable identity differs".to_owned());
    }
    let expected = read_fixture(Path::new(WORK), &format!("{writer}.argv"))
        .ok_or_else(|| "fixture incumbent argument receipt unavailable".to_owned())?;
    match read_fixture(&proc, "cmdline") {
        Some(actual) if actual == expected => Ok(()),
        _ => Err("fixture incumbent argument vector differs".to_owned()),
    }
}

pub fn stop_writer(writer: &str) -> Result<(), String> {
    if std::fs::metadata("/run/.containerenv").is_err() {
        return Err("fixture incumbent guard requires the Podman guest".to_owned());
    }
    let (pid, ticks) = identity_pair(&format!("{writer}.process"))?;
    if pid <= 1 || pid > MAX_PID {
        return Err("fixture incumbent PID outside the guest range".to_owned());
    }
    let raw = i32::try_from(pid)
        .map_err(|_| "fixture incumbent PID outside the guest range".to_owned())?;
    let process =
        Pid::from_raw(raw).ok_or_else(|| "fixture incumbent process unavailable".to_owned())?;
    let handle = pidfd_open(process, PidfdFlags::empty())
        .map_err(|error| format!("fixture incumbent pidfd unavailable: {error}"))?;
    verify(writer, pid, ticks)
        .and_then(|()| {
            pidfd_send_signal(&handle, Signal::TERM).map_err(|error| Chain(&error).to_string())
        })
        .map_err(|error| format!("check fixture incumbent and requested action: {error}"))?;
    drop(handle);
    crate::console::print_line(&format!(
        "fixture {writer} verified: pid={pid} start_ticks={ticks} term_sent=true"
    ))
}
