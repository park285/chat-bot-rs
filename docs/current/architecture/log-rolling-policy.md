# 로그 롤링 정책

hololive-bot의 로그 롤링 기준을 동일하게 반영한 ChatBotRs 로그 보존·회전 정책. 2026-06-05 수립.

기준 출처(hololive-bot):
- 파일 로그 구현: shared-rs `logging` 크레이트(`iris-shared-logging`)의 파일 lane과 archive 정리, hololive-bot은 `hololive-shared` `entrypoint::file_logger`로 설치

## 3계층 구조

| 계층 | 메커니즘 | 기준값 | 오버라이드 |
|---|---|---|---|
| 1. 컨테이너 stdout | podman `journald` 드라이버(Quadlet `LogDriver=journald`) | host journald 보존 정책, unit `LogRateLimitIntervalSec=30s`·`LogRateLimitBurst=20000` | Quadlet unit 수정 |
| 2. 앱 파일 로그 | shared-rs `logging` 크레이트의 파일 lane — 일중 크기 안전판 | 활성 5MB 도달 시 회전, 백업 5개, 30일 보존, gzip 압축 | env: `LOG_MAX_SIZE_MB`(5) `LOG_MAX_BACKUPS`(5) `LOG_MAX_AGE_DAYS`(30) `LOG_COMPRESS`(true) |
| 3. 일일 롤업 | systemd timer `chatbotrs-daily-log-rollup.timer` (00:05 KST, `Persistent=true`) | `logs/*.log` → `logs/archive/<service>-YYYY-MM-DD.log.tar.gz` 스냅샷 후 활성 파일을 비우고 압축, 30일 경과 아카이브 삭제 | unit env: `LOG_ROLLUP_FILES`, `LOG_ARCHIVE_RETENTION_DAYS` |

주 롤링은 계층 3(일일)이고, 계층 2는 하루 안에 5MB를 넘는 경우의 분할 안전판이다. 파일 lane이 만든 `.gz` 백업은 shared-rs `logging`의 정리 단계가 `logs/archive/`로 이동·정리한다.

## ChatBotRs 적용 지점

- 로거: shared-rs `logging` 크레이트(루트 `Cargo.toml`이 crates.io 버전으로 고정)의 tracing JSON lane. `crates/provider/src/config/shared.rs`가 `LOG_*` 값을 `logging::Config`로 읽는다.
  - stdout lane은 drop-on-full 비동기 writer(큐 256줄, stdout fd 정체 방어)이고, 파일 쓰기와 회전은 전용 스레드가 맡는다. 로그를 남기는 스레드는 파일 대기열(256줄)이 찼을 때만 기다린다.
  - 민감 키 마스킹이 함께 적용되고, ChatBotRs 전용 가림 키(`room`, `thread_id`, `session_thread_id`)는 `logging::Policy`로 넘긴다.
  - 회전값이 0 이하면 부팅 에러(config validate와 logging 설정의 이중 가드).
- env 로드: `crates/provider/src/config/shared.rs` `LOG_MAX_*` (hololive-shared와 동일 키·기본값).
- 인코딩: `LOG_FORMAT`(기본 `json`)이 `crates/provider/src/config/shared.rs`를 거쳐 stdout·파일 두 lane에
  동일하게 적용된다. v0.2.0 이전에는 이 인자가 logger 생성에서 버려져 값과 무관하게 text로 기록됐고,
  v0.2.0부터 기본값 json이 실제로 반영되므로 아카이브된 과거 로그와 신규 로그의 포맷이 다르다.
  허용 값은 `json`(기본)뿐이며 `text`를 포함한 그 외 값은 config validate에서 부팅을 거부한다
  (text 인코더 제거에 따른 JSON 단일 계약).
- Quadlet: application log rotation env(`LOG_MAX_*`)는 `chatbotrs-bot` unit(helper가 렌더링한 `bot-interpolated.env`)만 소유한다.
- 타임스탬프 KST는 코드 변환이 아니라 `deploy/docker/Dockerfile`의 `ENV TZ=Asia/Seoul`(+운영 Quadlet `TZ`)로 보장한다.

## 운영 절차

설치(1회, sudo 필요):

```bash
sudo cp scripts/systemd/chatbotrs-daily-log-rollup.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now chatbotrs-daily-log-rollup.timer
```

검증:

```bash
systemctl list-timers chatbotrs-daily-log-rollup.timer
LOG_ROOT=$(pwd)/logs LOG_ROLLUP_DATE=$(date -d yesterday +%F) scripts/logs/daily-rollup-logs.sh once  # 수동 1회
ls -la logs/archive/
```

실패했을 때:

- 겹친 실행은 `LOG_ROLLUP_LOCK_DIR`(기본값은 `LOG_ROLLUP_STATE_DIR` 아래의 `lock`이며, 둘 다 지정하지 않으면 `.tmp/daily-rollup/lock`) 디렉터리에 건 `flock`으로 막습니다. 프로세스가 끝나면 잠금이 풀리므로, 디렉터리가 남아 있어도 지울 필요가 없습니다. 디렉터리의 존재로 실행 여부를 판단하는 r1.0.54 이하의 스크립트로 되돌릴 때만 실행 중인 롤업이 없는지 확인한 뒤 이 디렉터리를 지우십시오.
- 오류에 `preserved staging at <경로>`가 나오면 원본 로그가 이미 비워졌을 수 있습니다. 그 경로(`LOG_ROLLUP_STATE_DIR/stage-<service>.*`)의 사본을 확인하고 필요한 로그를 옮긴 뒤 디렉터리를 지우십시오. `.tail`이 있으면 스냅샷 이후 들어온 로그입니다. 활성 파일과 중복된 앞부분을 확인한 뒤 복구하십시오. 다음 실행은 이 디렉터리를 읽거나 지우지 않습니다.

## 배포 전제

롤업은 활성 로그에 배타 잠금을 잡고 파일을 비웁니다. 같은 파일에 쓸 때와 회전할 때 공유 잠금을 잡는 로거와 함께 배포해야 합니다. 기존 고정 버전이나 잠금에 참여하지 않는 다른 작성자가 있으면 마지막 확인과 파일을 비우는 사이에 새 로그가 유실될 수 있습니다.

로깅은 shared-rs `logging` 크레이트를 crates.io 버전으로 고정해 쓰므로, 로거 변경은 shared-rs에서 병합·게시한 뒤 루트 `Cargo.toml`의 버전을 올려 `deploy/docker/Dockerfile` 빌드에 포함한다.
