#!/bin/sh
# Installs trainset, or a newer one, and runs `trainset up`:
#
#   curl -fsSL https://github.com/marshalyard/trainset/releases/latest/download/install.sh | sh
#
# It puts one file in place, /usr/local/bin/trainset, after comparing its checksum. `up` then asks before it installs
# Docker. TRAINSET_DOWNLOAD names another place for the files, such as that of one version:
# https://github.com/marshalyard/trainset/releases/download/v0.2.0
set -eu

from=${TRAINSET_DOWNLOAD:-https://github.com/marshalyard/trainset/releases/latest/download}

fail() {
  echo "$1" >&2
  exit 1
}

get() {
  case $from in
    # Not to be led elsewhere, either.
    https://*) curl -fsSL --proto =https "$from/$1" -o "$1" ;;
    *) curl -fsSL "$from/$1" -o "$1" ;;
  esac || fail "$from/$1 cannot be downloaded, so nothing was installed"
}

# Called by the last line, so that half of this file does nothing.
main() {
  [ "$(uname -s)" = Linux ] || fail "trainset needs Linux"
  case $(uname -m) in
    x86_64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) fail "there is no trainset for $(uname -m)" ;;
  esac
  root=
  if [ "$(id -u)" != 0 ]; then
    command -v sudo >/dev/null || fail "run this as root, as there is no sudo"
    root=sudo
  fi

  folder=$(mktemp -d)
  trap 'rm -rf "$folder"' EXIT
  trap 'exit 1' INT TERM
  cd "$folder"
  get SHA256SUMS
  line=$(grep -m 1 -E "^[0-9a-f]{64}  trainset-[0-9.]+-$arch-linux\.tar\.gz\$" SHA256SUMS) ||
    fail "$from has no trainset for $arch"
  file=${line#*  }
  get "$file"
  echo "$line" | sha256sum -c - >/dev/null 2>&1 || fail "the checksum of $file is wrong, so nothing was installed"
  name=${file%.tar.gz}
  tar -xzf "$file" "$name/trainset"
  echo "$name, checksum ok"
  $root install -m 0755 "$name/trainset" /usr/local/bin/trainset
  echo
  $root /usr/local/bin/trainset up
}

main
