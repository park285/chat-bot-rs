use chatbot_state::storage::statedb::rehearse;

use super::flags::{Kind, Spec};
use super::invocation::Invocation;
use super::report;

pub(super) const COMMAND: &str = "verify-state-backup";
const FLAGS: &[Spec] = &[
    Spec {
        name: "backup",
        kind: Kind::Text,
        usage: "별도 WAL 파일이 없는 SQLite 백업 경로",
    },
    Spec {
        name: "work-dir",
        kind: Kind::Text,
        usage: "복원 사본을 보관할 새 디렉터리의 절대 경로",
    },
    Spec {
        name: "expect-migrations",
        kind: Kind::Text,
        usage: "백업에 이미 적용된 마이그레이션의 예상 개수",
    },
];

pub(super) async fn run(args: &[String], invocation: &mut Invocation<'_>) -> u8 {
    let Some(parsed) = invocation.subcommand(COMMAND, FLAGS, args) else {
        return 2;
    };
    let backup = parsed.text("backup");
    let work = parsed.text("work-dir");
    if backup.is_empty() || work.is_empty() {
        report::stage_text(
            invocation.stderr,
            COMMAND,
            "--backup and --work-dir are required",
        );
        return 2;
    }
    let Ok(expected) = parsed.text("expect-migrations").parse::<usize>() else {
        report::stage_text(
            invocation.stderr,
            COMMAND,
            "--expect-migrations must be a non-negative integer",
        );
        return 2;
    };
    match rehearse(backup.into(), work.into(), expected).await {
        Ok((from, to)) => {
            let summary = format!(
                "{{\"before\":{from},\"after\":{to},\"integrity\":\"ok\",\"reopened\":true}}\n"
            );
            invocation.write_report(COMMAND, summary.as_bytes(), 0)
        }
        Err(error) => {
            report::stage_text(invocation.stderr, COMMAND, error);
            1
        }
    }
}
