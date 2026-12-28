#!/bin/sh
# Runs the commands that trainset shows on a system without Docker. For a container, as root; it cannot start Docker,
# and only shows that the packages are there, and would start with the machine. Give it the program.
set -eux

if "$1" up >said 2>&1; then exit 1; fi
cat said
sed -n 's/^  //p' said >commands
grep -q "^systemctl enable --now docker.service$" commands
sed -i 's/enable --now/enable/' commands
# Arch's image comes without the lists of packages, which a machine has.
if command -v pacman; then pacman -Sy; fi
if command -v apt-get; then apt-get update && apt-get install --yes systemd; fi
sh -ex commands
docker --version
docker compose version
[ "$(systemctl is-enabled docker.service)" = enabled ]
