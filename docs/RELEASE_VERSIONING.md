# 릴리즈 버전 관리

ChatBotRs의 현재 릴리즈 버전 단일 기준은 저장소 루트의 `VERSION`입니다. 값은 `v` 접두사
없는 안정 SemVer `MAJOR.MINOR.PATCH` 형식으로 관리하며 Git tag에는 `r` 접두사를 붙입니다(`r<version>`).
배포 build metadata와 container image label도 이 값을 사용합니다.

## 번호 재시작

스택 전체 결정으로 앱 버전 번호를 1.0.0부터 다시 시작했습니다. `r1.0.0`부터 `VERSION`과 tag가 새 번호 체계를 씁니다. 기존 `v<version>` tag와 `CHANGELOG.md`의 `## v<version>` 절은
이전 번호 체계의 기록으로 남기고, 새 tag를 `v` 접두사로 만들지 않습니다. 두 체계의 번호는 겹치므로 버전 숫자만으로
신구를 비교하지 않고 tag 접두사나 Git 계보로 구분합니다.

## 릴리즈 시점

- 버전과 tag는 실제로 배포하거나 게시할 artifact를 만들 때만 올립니다. PR을 병합할 때마다 올리지 않습니다.
- 병합한 변경은 `CHANGELOG.md`의 `미출시`에 누적하고, 배포할 때 직전 릴리즈 이후의 변경 전체를 한 버전으로 묶습니다.
- 같은 배포에서 버전을 연달아 만들지 않습니다. tag 전 검증에서 찾은 결함은 같은 버전 안에서 고칩니다.
- 배포 artifact가 달라지지 않는 변경(문서, 시험, CI, 개발 도구)은 버전을 올리지 않습니다.

## 버전 변경 기준

- 릴리즈마다 변경의 성격과 관계없이 `PATCH`만 1 올립니다(예: `r1.0.0` → `r1.0.1`).
- `MINOR`와 `MAJOR`는 사용자가 명시적으로 요청할 때만 올리고, 이때 아래 자릿수는 0으로 되돌립니다.

## 릴리즈 절차

1. `VERSION`을 변경합니다.
2. `CHANGELOG.md`의 `미출시` 항목을 `## r<version> - YYYY-MM-DD` 구간으로 옮기고, 이 버전과 tag가
   붙은 최근 두 버전까지 남기고 그보다 오래된 구간은 지웁니다. 그 사이에 tag 없이 준비만 된 구간은 세지 않고 남깁니다.
3. 저장소의 pre-push gate를 `FULL_PRE_PUSH=true`로 통과시킵니다. 릴리즈 commit은 `VERSION`·Markdown만 바꾸므로
   이 값이 없으면 문서 전용 경로로 끝납니다. 릴리즈 버전·CHANGELOG는 변경 검토에서 확인합니다.
4. 검증된 릴리즈 commit을 `main`에 반영하고 반영된 `main` commit의 SHA를 기록합니다. squash 병합은 SHA가
   달라지므로 그 commit의 tree가 검증한 tree와 같은지 확인하고, 다르면 그 commit에서 2단계부터 다시 진행합니다.
5. tag를 만들기 전에 그 commit의 깨끗한 checkout에서 운영 이미지를 빌드합니다. 같은 버전을 다시 빌드할 때
   Podman이 이전 commit의 라벨을 재사용할 수 있어 릴리즈 빌드에는 레이어 캐시를 쓰지 않습니다.
   `scripts/chatbotrs-redeploy.sh`의 `build_chatbotrs_candidate_image`와 같은 방식으로
   `podman build --no-cache --platform <대상 호스트 플랫폼> -f deploy/docker/Dockerfile --target bot`에
   `VERSION`(루트 버전), `REVISION`(전체 commit SHA), `CREATED`(`git show -s --format=%ct`를 UTC
   `%Y-%m-%dT%H:%M:%SZ`로 변환)를 각각 `--build-arg`로 넘깁니다.
   `podman image inspect`로 이미지 ID를 기록하고 OS·아키텍처와 `org.opencontainers.image.*`의 `version`·`revision`·`created`
   라벨이 대상 플랫폼·버전·전체 SHA·UTC 시각과 모두 일치하는지 확인합니다. 하나라도 다르면 tag 발행을 중단합니다.
   그 이미지 ID로 `podman create`한 컨테이너에서 `/app/chat-bot`과 `/app/healthcheck`를 꺼내
   `python3 -I scripts/lib/chatbotrs-binary-provenance.py <chat-bot 경로> <healthcheck 경로> Cargo.lock`으로 함께 검사합니다. 바이너리에 내장된
   cargo-auditable 의존성 목록이 모두 `Cargo.lock`에 있고, 내장된 `Cargo.lock` SHA-256이 checkout과 같아야 합니다.
   재배포 스크립트는 검증용 컨테이너에 매번 고유 이름과 소유 라벨을 지정합니다. 생성 도중 실패하거나 검증 중
   HUP·INT·TERM을 받으면 설치 전에 중단합니다. 취소할 때 검증 명령 그룹에 TERM을 보내고 2초 뒤에도 명령이 실행 중이면
   강제로 종료합니다. 소유 확인과 삭제는 신호를 받은 배포 그룹과 분리해 명령당 30초를 허용하고, 2초의 종료 유예를 둡니다.
   소유 라벨이 일치하는 컨테이너만 전체 ID로 삭제합니다. 소유 확인이나 삭제에 실패하면 출력된 이름 또는 ID로 잔여 컨테이너를 확인합니다.
   실패하면 같은 `VERSION`에서 고친 뒤 2단계부터 다시 진행합니다.
6. tag 생성·push 승인을 받고 같은 이름의 tag가 로컬과 원격에 없는지 확인한 뒤, 4단계에서 기록한 `main`
   commit에 annotated tag `r<version>`을 만들어 승인된 publish 절차로 push합니다. 배포는 `r<VERSION>` tag가 가리키는 commit의 깨끗한 checkout에서만 합니다. 릴리즈 사이의 `main`은 직전 릴리즈의 `VERSION`을 그대로 가지므로 tag 없는 commit을 그 이름으로 배포하지 않습니다.

지운 구간은 `CHANGELOG.md`의 Git 이력과 tag에 남습니다. tag가 없는 과거 버전에 추정 SemVer나 새 tag를 소급해서 붙이지 않습니다.

## CI 검증 범위

- `BASE_SHA`·`HEAD_SHA`는 활성 Git hook이 실제 push 범위로 전달합니다. 코드·설정·스크립트,
  `Cargo.toml`·`Cargo.lock` 변경이 함께 있으면 전체 게이트를 실행합니다. `docs/` 안의 실행 파일도 같습니다.
- 범위가 없으면 전체 게이트를 실행하고, 잘못된 범위는 실패시킵니다. `FULL_PRE_PUSH=true`는
  경량 분류보다 우선합니다. 활성 stack hook의 tag 발행·ref 삭제 전체 검증 정책은 유지합니다.
- 전체 게이트는 주석 금지 scan, 형식 검증, SQL 검사, Rust 게이트(rustfmt, clippy, 일회용 Valkey를 쓰는
  workspace 테스트)와 `cargo audit`·`cargo deny`를 수행합니다. 상태 DB 테스트는 테스트마다 임시 SQLite 파일을
  만들어 격리합니다.
- GitHub Actions의 `ci`는 pull request, `main` push, 수동 실행에서 돕니다. `rust` 작업이 shell 구문을 검사한 뒤
  로컬과 같은 `rust-gate.sh`(rustfmt, clippy, 일회용 Valkey를 쓰는 workspace 테스트)를 실행하고, `fast-gate`가 그 결과를
  모읍니다. `security`는 `main` push, 매주, 수동 실행에서 고정 버전의 cargo-audit·cargo-deny를 설치하고 로컬
  pre-push와 같은 `--audit` 경로를 실행합니다.
- SQL 검사는 `cargo run -q -p chatbot-tools --locked -- check-sql` 한 경로에서 migration 번호,
  runtime SQL의 DDL, 그리고 inbox 소유 구현
  (`crates/state/src/storage/webhook_inbox/queries/`) 밖의 inbox 직접 쓰기를 확인합니다. SQL 자산은 하위 디렉터리까지
  순회하고, 소스의 인라인 SQL 문자열 리터럴도
  읽습니다. SQL 식별자·문자열·주석을 구분합니다.
  동적으로 조립되는 SQL 전체를 증명하는 검사기는 아니며, 실제 DB 계약 테스트는 유지합니다.
  테스트 fixture는 runtime 검사에서 제외합니다.
- Quadlet unit은 실제 생성기(`quadlet -dryrun`)로 설치 가능성과 생성되는 service 집합(bot·preflight·network)을 검사합니다.
  렌더링한 bot env의 보간 의미, podman env-file 호환성, 이미지 ID·platform 바인딩은 helper 함수 실행으로 확인합니다.
  재배포 순서(dry-run 뒤 설치, 사전 검사 → writer mask → (선택) 상태 초기화 → 이미지 교체 → unmask)와 비밀 비노출은
  가짜 podman·systemctl·quadlet으로 `chatbotrs-redeploy.sh` 전체를 실행해 확인합니다.
  퇴역한 PostgreSQL 자격 키(`DATABASE_URL` 등)는 값과 `_FILE` 형태 모두 읽지 않고 무시합니다. 원문 문자열·내부 배열 복사·
  SQL 작성 위치·퇴역 이름 재등장 검사는 두지 않습니다.
- 검사 추가는 기존 lint·테스트가 놓치는 제품 결함을 근거로 합니다. 문서·구현 형태 고정 검사,
  검사기 자체 테스트, 게이트 결과 캐시·증명 파일을 추가하지 않습니다. 릴리즈 문서 정합성과
  문서 식별자 재등장 검사는 게이트에서 제외합니다.

