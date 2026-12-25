#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "usage: cross-toolchain <target-arch> <build-arch> <env-file>" >&2
  exit 2
}

(( $# == 3 )) || usage
target_arch=$1
build_arch=$2
env_file=$3

case "$target_arch" in
  amd64) triple=x86_64-unknown-linux-gnu gnu=x86_64-linux-gnu compiler=gcc-x86-64-linux-gnu libc=libc6-dev-amd64-cross ;;
  arm64) triple=aarch64-unknown-linux-gnu gnu=aarch64-linux-gnu compiler=gcc-aarch64-linux-gnu libc=libc6-dev-arm64-cross ;;
  *) echo "cross-toolchain: unsupported target architecture: ${target_arch}" >&2; exit 1 ;;
esac

channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)
rustup toolchain install --no-self-update --profile minimal --target "$triple" "$channel"
installed=$(rustc --version | cut -d ' ' -f 2)
if [[ -z $channel || $channel != "$installed" ]]; then
  echo "cross-toolchain: rust-toolchain.toml selects ${channel:-nothing} but rustc is ${installed}" >&2
  exit 1
fi

pin_debian_snapshot() {
  local sources=/etc/apt/sources.list.d/debian.sources main security
  main=$(sed -n 's|^# \(http://snapshot\.debian\.org/archive/debian/[0-9]\{8\}T[0-9]\{6\}Z\)$|\1|p' "$sources")
  security=$(sed -n 's|^# \(http://snapshot\.debian\.org/archive/debian-security/[0-9]\{8\}T[0-9]\{6\}Z\)$|\1|p' "$sources")
  if [[ -z $main || -z $security ]]; then
    echo "cross-toolchain: the base image records no Debian snapshot in ${sources}" >&2
    exit 1
  fi
  sed -i -e "s|^URIs: http://deb.debian.org/debian\$|URIs: ${main}|" \
    -e "s|^URIs: http://deb.debian.org/debian-security\$|URIs: ${security}|" "$sources"
}

if [[ $target_arch != "$build_arch" ]]; then
  pin_debian_snapshot
  apt-get -o Acquire::Check-Valid-Until=false update
  apt-get install -y --no-install-recommends "$compiler" "$libc"
  rm -rf /var/lib/apt/lists/*
fi

variable=${triple//-/_}
mkdir -p "$(dirname "$env_file")"
cat >"$env_file" <<EOF
export CARGO_BUILD_TARGET=${triple}
export CARGO_TARGET_${variable^^}_LINKER=${gnu}-gcc
export CC_${variable}=${gnu}-gcc
export AR_${variable}=${gnu}-ar
export OBJCOPY=${gnu}-objcopy
export READELF=${gnu}-readelf
EOF
