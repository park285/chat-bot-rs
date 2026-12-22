#!/usr/bin/env bash

chatbotrs_source_git() {
  local repo_path="$1"
  shift
  GIT_OPTIONAL_LOCKS=0 git -c "safe.directory=${repo_path}" -C "$repo_path" "$@"
}

clean_git_source_revision() {
  local repo_path="$1"
  local label="$2"
  local status revision

  if ! chatbotrs_source_git "$repo_path" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    echo "[chatbotrs-redeploy] ${label} build source is not a git worktree: ${repo_path}" >&2
    return 1
  fi

  status="$(chatbotrs_source_git "$repo_path" status --porcelain --untracked-files=normal)"
  if [[ -n "$status" ]]; then
    echo "[chatbotrs-redeploy] refusing to build from dirty ${label} worktree: ${repo_path}" >&2
    printf '%s\n' "$status" >&2
    return 1
  fi

  revision="$(chatbotrs_source_git "$repo_path" rev-parse HEAD)"
  if [[ ! "$revision" =~ ^[0-9a-f]{40}$ ]]; then
    echo "[chatbotrs-redeploy] ${label} HEAD is not a full git revision: ${revision}" >&2
    return 1
  fi

  printf '%s\n' "$revision"
}

require_matching_revision() {
  local name="$1"
  local configured="$2"
  local actual="$3"

  if [[ -n "$configured" && "$configured" != "unknown" && "$configured" != "$actual" ]]; then
    echo "[chatbotrs-redeploy] ${name} does not match build source HEAD: configured=${configured}, actual=${actual}" >&2
    return 1
  fi
}

configure_chatbotrs_build_metadata() {
  local root_dir="$1"
  local chatbotrs_revision
  local release_version
  local commit_epoch
  local commit_timestamp

  chatbotrs_revision="$(clean_git_source_revision "$root_dir" "chat-bot-rs")" || return 1

  require_matching_revision "REVISION" "${REVISION:-}" "$chatbotrs_revision" || return 1

  if [[ ! -r "${root_dir}/VERSION" ]]; then
    echo "[chatbotrs-redeploy] VERSION file is missing or unreadable: ${root_dir}/VERSION" >&2
    return 1
  fi
  release_version="$(<"${root_dir}/VERSION")"
  if [[ ! "${release_version}" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    echo "[chatbotrs-redeploy] VERSION must use MAJOR.MINOR.PATCH: ${release_version}" >&2
    return 1
  fi
  if [[ -n "${VERSION:-}" && "${VERSION}" != "dev" && "${VERSION}" != "unknown" && "${VERSION}" != "${release_version}" ]]; then
    echo "[chatbotrs-redeploy] configured VERSION does not match the repository VERSION: configured=${VERSION}, actual=${release_version}" >&2
    return 1
  fi

  REVISION="$chatbotrs_revision"
  VERSION="${release_version}"
  commit_epoch="$(chatbotrs_source_git "$root_dir" show -s --format=%ct "$chatbotrs_revision")"
  if [[ ! "$commit_epoch" =~ ^[0-9]+$ ]]; then
    echo "[chatbotrs-redeploy] failed to resolve commit timestamp for ${chatbotrs_revision}" >&2
    return 1
  fi
  commit_timestamp="$(date -u -d "@${commit_epoch}" +%Y-%m-%dT%H:%M:%SZ)"
  if [[ -n "${CREATED:-}" && "$CREATED" != "unknown" && "$CREATED" != "$commit_timestamp" ]]; then
    echo "[chatbotrs-redeploy] configured CREATED does not match the source commit timestamp" >&2
    return 1
  fi
  CREATED="$commit_timestamp"

  export VERSION REVISION CREATED
}
