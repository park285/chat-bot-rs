#!/usr/bin/env bash

select_chatbot_checks() {
  local base="$1" head="$2" path crate
  local -a changed=()
  local -A rust_dirs=()
  mapfile -d '' -t changed < <(git diff --no-ext-diff --no-renames --name-only -z "$base" "$head" --) || return
  wait "$!" || return

  declare -gA checks=([metadata]=true [fmt]=false [shell]=false [persona]=false [formal]=false [sql]=false [rust_packages]=none)
  for path in "${changed[@]}"; do
    case "$path" in
      configs/skills/* | */testdata/* | */fixtures/*) ;;
      *.md) continue ;;
    esac
    if [[ "$path" != VERSION ]]; then
      checks[metadata]=false
    fi
    case "$path" in
      .gitignore | LICENSE | .env.example) continue ;;
      eval/persona/run-eval.sh)
        checks[shell]=true
        checks[persona]=true
        ;;
      *.sh) checks[shell]=true ;;
      *.mjs) checks[persona]=true ;;
      *.rs | *.sql)
        checks[sql]=true
        if [[ "${checks[rust_packages]}" == none ]]; then checks[rust_packages]=chatbot-tools; fi
        ;;
    esac
    case "$path" in
      .github/workflows/ci.yml | scripts/ci/changed-checks.sh | scripts/ci/affected-packages.jq)
        checks[formal]=true
        checks[shell]=true
        checks[persona]=true
        checks[sql]=true
        checks[rust_packages]=all
        ;;
      verification/* | scripts/ci/verify-tools.sh | scripts/ci/lean-axiom-audit.lean | scripts/ci/pre-push-gate.sh)
        checks[formal]=true
        ;;
      eval/persona/*) checks[persona]=true ;;
      configs/personas.yml | configs/prompts.ko.yml | configs/schemas/bot.json)
        checks[persona]=true
        checks[rust_packages]=all
        ;;
      scripts/verify/* | scripts/http3-control-smoke.sh) ;;
      scripts/ci/rust-gate.sh | scripts/ci/lib/*)
        checks[rust_packages]=all
        ;;
      scripts/ci/*) ;;
      VERSION | scripts/* | deploy/* | tools/chatbot-tools/*)
        if [[ "$path" == tools/chatbot-tools/* ]]; then checks[sql]=true; fi
        if [[ "${checks[rust_packages]}" == none ]]; then checks[rust_packages]=chatbot-tools; fi
        ;;
      chatbot/* | crates/* | Cargo.toml | Cargo.lock)
        checks[formal]=true
        checks[sql]=true
        case "$path" in
          chatbot/*) rust_dirs[chatbot]=1 ;;
          crates/*/*)
            crate="${path#crates/}"
            rust_dirs["crates/${crate%%/*}"]=1
            ;;
          *) checks[rust_packages]=all ;;
        esac
        ;;
      .ast-grep/* | sgconfig.yml | deny.toml | .github/workflows/security.yml) ;;
      *) checks[rust_packages]=all ;;
    esac
    case "$path" in
      *.rs | *.toml | Cargo.lock | rust-toolchain | .cargo/* | scripts/ci/* | .github/workflows/ci.yml)
        checks[fmt]=true
        ;;
    esac
  done

  if (( ${#rust_dirs[@]} )) && [[ "${checks[rust_packages]}" != all ]]; then
    if [[ "${3:-}" == --local ]]; then
      checks[rust_packages]=all
      return 0
    fi
    rust_dirs[chatbot]=1
    rust_dirs[tools/chatbot-tools]=1
    checks[rust_packages]="$(cargo metadata --locked --offline --no-deps --format-version 1 |
      jq -er -L scripts/ci --args 'include "affected-packages"; affected($ARGS.positional; true)' "${!rust_dirs[@]}")" || return 1
  fi
}
