#!/usr/bin/env bash
# Sets up the platform with the real Docker, runs a function with an event, and restarts Docker. It changes the
# machine that it runs on, and leaves it so: use one that can be thrown away. Give it the component of roundhouse's
# example `order-total`. It needs `oras` and `sudo`.
set -euo pipefail

cd "$(dirname "$0")/.."
wasm=$1
trainset=$PWD/target/release/trainset
settings=/etc/marshalyard/trainset.yaml
work=$(mktemp -d)

fail() {
  echo "FAIL: $1" >&2
  sudo docker ps --all >&2
  for id in $(sudo docker ps --all --quiet); do sudo docker logs --tail 30 "$id" >&2; done
  exit 1
}
step() { echo; echo "== $1"; }
# A token of the owner, signed by stationmaster's own command.
token() {
  sudo docker run --rm --user "$(id -u):$(id -g)" -v "$HOME/.config/marshalyard/operator.key:/operator.key:ro" \
    -e STATIONMASTER_ACCOUNT=stationmaster::account/owner -e STATIONMASTER_KEY=/operator.key \
    "$(sudo docker inspect --format '{{.Config.Image}}' marshalyard-home-stationmaster-1)" token --for "$1"
}
# What roundhouse counted since it started.
calls() {
  curl -s http://127.0.0.1:8090/metrics |
    sed -n 's/^roundhouse_calls_total{tenant="default",function="order-total",result="ok"} //p'
}
send() {
  curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8080/events \
    -H "Marshalyard-Token: $(token pointsman)" -H 'content-type: application/json' \
    -H 'ce-specversion: 1.0' -H "ce-id: $1" -H 'ce-source: /shop' -H 'ce-type: order.created' \
    -d '{"items":[{"price":5,"quantity":2}]}'
}
answers() {
  for _ in $(seq 60); do
    [ "$(calls)" = "$1" ] && return
    sleep 1
  done
  fail "the function was called '$(calls)' times and not $1"
}

step "a plan changes nothing"
sudo "$trainset" plan
[ ! -e /var/lib/marshalyard ] || fail "plan made a folder"

step "the first up"
time sudo "$trainset" up
[ "$(stat -c %U:%a "$HOME/.config/marshalyard/operator.key")" = "$(id -un):600" ] || fail "the key is not its owner's"
[ "$(sudo stat -c %u:%a /var/lib/marshalyard/data/goodshed)" = 65532:700 ] || fail "wrong owner of the data"
[ "$(sudo docker ps --quiet | wc -l)" = 4 ] || fail "not all of them run"
grep -q "^# name: home" "$settings" || fail "there is no file with the settings"

step "pushing a function"
token goodshed | oras login --plain-http localhost:8070 -u token --password-stdin
cp "$wasm" "$work/order-total.wasm"
(cd "$work" && oras push --plain-http --artifact-type application/wasm localhost:8070/default/order-total:v1 \
  order-total.wasm:application/wasm) | tee "$work/pushed"
digest=$(sed -n 's/^Digest: //p' "$work/pushed")

step "running it"
sudo tee "$settings" <<YAML
components:
  roundhouse:
    config:
      functions:
        order-total: { runtime: wasm, component: "goodshed:8070/default/order-total@$digest" }
  pointsman:
    config:
      destinations:
        order-total: { url: "http://roundhouse:8090/functions/order-total", sign_for: roundhouse }
      routes: [{ match: { type: "order.*" }, to: [order-total] }]
YAML
sudo "$trainset" plan
time sudo "$trainset" up
[ "$(send 1)" = 202 ] || fail "the event was not accepted"
answers 1

step "nobody else can reach it"
open=$(sudo ss -Hltn | awk '{print $4}' | grep -E ':(8060|8070|8080|8090)$' | grep -v '^127\.0\.0\.1:' || true)
[ -z "$open" ] || fail "reachable from outside: $open"
code=$(curl -s -o /dev/null -w '%{http_code}' -d '{}' http://127.0.0.1:8080/events)
[ "$code" = 401 ] || fail "an event without a token got $code"

step "a second up changes nothing"
before=$(sudo docker ps --quiet --no-trunc | sort)
sudo "$trainset" plan | grep -q "Everything is as the file says" || fail "there is something to change"
sudo "$trainset" up
[ "$(sudo docker ps --quiet --no-trunc | sort)" = "$before" ] || fail "something was started again"

step "a mistake changes nothing"
sudo cp "$settings" "$work/good.yaml"
sudo sed -i 's/runtime: wasm/runtime: wasp/' "$settings"
if sudo "$trainset" up; then fail "it took a mistake"; fi
[ "$(sudo docker ps --quiet --no-trunc | sort)" = "$before" ] || fail "something was started again"
sudo cp "$work/good.yaml" "$settings"

step "after Docker is restarted, as after a restart of the machine"
sudo systemctl restart docker
for _ in $(seq 60); do curl -sf http://127.0.0.1:8080/readyz >/dev/null && break; sleep 1; done
for _ in $(seq 60); do code=$(send 2) && [ "$code" = 202 ] && break; sleep 1; done
[ "$code" = 202 ] || fail "after the restart, an event got $code"
answers 1

step "a component that is gone is put back"
sudo docker rm --force marshalyard-home-goodshed-1
sudo "$trainset" up
[ "$(sudo docker ps --quiet | wc -l)" = 4 ] || fail "not all of them run"

step "memory at rest"
sudo docker stats --no-stream --format '{{.Name}} {{.MemUsage}}'
ps -C dockerd,containerd,containerd-shim-runc-v2,docker-proxy -o comm=,rss= | awk '{a[$1]+=$2} END {for (n in a) print n, int(a[n]/1024) " MiB"}'
echo; echo "ok"
