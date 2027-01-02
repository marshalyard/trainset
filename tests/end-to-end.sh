#!/usr/bin/env bash
# Installs trainset and Docker with `install.sh`, runs a function with an event, restarts Docker, and removes it all.
# It changes the machine that it runs on, and REMOVES THE DOCKER THAT IS THERE: use one that can be thrown away, with
# Ubuntu, Rust and `sudo`. Give it the folder with the files of a release.
set -euo pipefail

cd "$(dirname "$0")/.."
here=$PWD
release=$(realpath "$1")
settings=/etc/marshalyard/trainset.yaml
yard=/var/lib/marshalyard
work=$(mktemp -d)
wrong=$(mktemp -d)

fail() {
  echo "FAIL: $1" >&2
  sudo docker ps --all >&2
  for id in $(sudo docker ps --all --quiet); do sudo docker logs --tail 30 "$id" >&2; done
  exit 1
}
step() { echo; echo "== $1"; }
# What roundhouse counted since it started.
calls() {
  curl -s http://127.0.0.1:8090/metrics |
    sed -n "s/^roundhouse_calls_total{tenant=\"default\",function=\"order-total\",result=\"ok\"} //p"
}
send() {
  curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8080/events \
    -H "Marshalyard-Token: $(trainset token --for pointsman)" -H 'content-type: application/json' \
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
# The owner changes what stationmaster knows about the tenant `default`.
station() {
  curl -sf -X "$1" "http://127.0.0.1:8060/v1/tenants/default/$2" \
    -H "Marshalyard-Token: $(trainset token --for stationmaster)" ${3:+-d "$3"}
}
# The policies of the group that the owner is in.
admins_have() {
  local members
  members=$(station GET group/admins | jq -c .spec.members)
  station PUT group/admins "{\"members\":$members,\"policies\":$1}" >/dev/null
}
# Waits until an event is answered with this.
sends() {
  for _ in $(seq 60); do
    [ "$(send "$2")" = "$1" ] && return
    sleep 1
  done
  fail "an event did not get $1"
}
# `yard` of a version of signalbox, in the folder where it runs.
yard() {
  sudo docker run --rm --network host --user "$(id -u):$(id -g)" -v "$PWD:/work:ro" -w /work \
    -v "$HOME/.config/marshalyard/operator.key:/key:ro" -e STATIONMASTER_KEY=/key \
    -e STATIONMASTER_ACCOUNT=stationmaster::account/owner \
    --entrypoint /usr/local/bin/yard "ghcr.io/marshalyard/signalbox:$1" "${@:2}"
}
running() { sudo docker ps --quiet --no-trunc | sort; }
# As someone does who types the command: the script comes from a pipe, and the answers from the terminal.
piped='curl -fsSL "$TRAINSET_DOWNLOAD/install.sh" | sh'
not_installed() { [ ! -e /usr/local/bin/trainset ] || fail "$1"; }

step "a machine without Docker"
sudo systemctl disable --now docker.service docker.socket containerd.service || true
sudo apt-get purge --yes -qq '^docker.*' '^moby-.*' containerd.io >/dev/null
sudo rm -rf /etc/apt/sources.list.d/docker* /usr/libexec/docker /usr/local/lib/docker ~/.docker
# Whoever uses such a machine for tests is in it already.
sudo groupdel docker
hash -r
if command -v docker; then fail "Docker is still there"; fi

step "a download that is not right installs nothing"
cp "$release"/* "$wrong"
for file in "$wrong"/trainset-*.tar.gz; do echo more >>"$file"; done
python3 -m http.server --bind 127.0.0.1 --directory "$wrong" 8001 2>/dev/null &
python3 -m http.server --bind 127.0.0.1 --directory "$release" 8000 2>/dev/null &
servers=$(jobs -p)
trap 'kill $servers' EXIT
for _ in $(seq 50); do curl -sf -o /dev/null http://127.0.0.1:8000 http://127.0.0.1:8001 && break; sleep 0.1; done
if TRAINSET_DOWNLOAD=http://127.0.0.1:8001 sh install.sh 2>"$work/said"; then fail "it took a wrong file"; fi
grep "checksum .* is wrong" "$work/said"
not_installed "the checksum was wrong"
export TRAINSET_DOWNLOAD=http://127.0.0.1:8000
# A connection that ends too early. The last line is `main`.
for lines in $(seq "$(($(wc -l <install.sh) - 1))"); do
  head -n "$lines" install.sh | sh 2>/dev/null || true
done
not_installed "half of the script did something"

step "nobody to ask: it says what is missing"
if setsid --wait sh -c "$piped" >"$work/said" 2>&1; then fail "it went on without Docker"; fi
cat "$work/said"
grep -q "As root, these commands install it" "$work/said"
if command -v docker; then fail "Docker was installed without a yes"; fi

step "a no is a no"
if tests/type.py "[y/N] " n sh -c "$piped"; then fail "it went on without Docker"; fi
if command -v docker; then fail "Docker was installed after a no"; fi
[ ! -e $yard ] || fail "a folder was made"

step "a yes installs Docker and the platform"
time tests/type.py "[y/N] " y sh -c "$piped"
[ "$(systemctl is-enabled docker.service)" = enabled ] || fail "Docker does not start with the machine"
[ -z "$(getent group docker | cut -d: -f4)" ] || fail "someone was added to the group docker"
[ "$(stat -c %U:%a "$HOME/.config/marshalyard/operator.key")" = "$(id -un):600" ] || fail "the key is not its owner's"
[ "$(sudo stat -c %u:%a $yard/data/goodshed)" = 65532:700 ] || fail "wrong owner of the data"
[ "$(running | wc -l)" = 7 ] || fail "not all of them run"
grep -q "^# name: home" "$settings" || fail "there is no file with the settings"
[ "$(sudo docker inspect --format '{{.Config.StopTimeout}}' marshalyard-home-pointsman-1)" = 30 ] || fail "too little time to stop"
if sudo docker logs marshalyard-home-pointsman-1 2>&1 | grep "limit on open files"; then fail "too few open files"; fi

step "the first function, declared with yard"
# The page names the version of yard, which has to be the one of the set.
version=$(sed -n 's|.*ghcr.io/marshalyard/signalbox:\([0-9.]*\).*|\1|p' tests/first-function.sh)
grep -A1 '^signalbox:' set.yaml | grep -qx "  version: $version" || fail "the page has another yard than the set"
(cd "$work" && bash -euxo pipefail "$here/tests/first-function.sh" | tee said)
grep -q '{"total":10}' "$work/said" || fail "the function did not answer"
grep -q "202 Accepted" "$work/said" || fail "the event was not accepted"
answers 2
# `yard status` fails unless every component is ready. The page ends with what was used.
grep -Eq "^logbook +ready " "$work/said" || fail "yard status does not show logbook"
grep -Eq "^function/order-total +2 calls, 0 failed, 0 throttled, " "$work/said" || fail "the calls were not counted"
grep -Eq "^subscription/orders +1 delivered, 0 failed attempts, 0 dead-lettered" "$work/said" ||
  fail "the delivery was not counted"
grep -Eq "^events received +1$" "$work/said" || fail "the event was not counted"
sudo trainset status

step "nobody else can reach it"
open=$(sudo ss -Hltn | awk '{print $4}' | grep -E ':(8030|8040|8041|8050|8060|8070|8080|8090)$' | grep -v '^127\.0\.0\.1:' || true)
[ -z "$open" ] || fail "reachable from outside: $open"
code=$(curl -s -o /dev/null -w '%{http_code}' -d '{}' http://127.0.0.1:8080/events)
[ "$code" = 401 ] || fail "an event without a token got $code"

step "a function in a container: docker push, then call it"
sudo cp "$settings" "$work/without.yaml"
printf 'components:\n  turntable: { enabled: true }\n' | sudo tee -a "$settings" >/dev/null
sudo trainset up | tee "$work/said"
[ "$(running | wc -l)" = 9 ] || fail "turntable and its gate do not run"
[ "$(sudo stat -c %u:%a $yard/run)" = 65532:700 ] || fail "others can open turntable's files"
sudo trainset status
sudo trainset plan | grep -q "Everything is as the file says" || fail "there is something to change"
mkdir "$work/image"
cat >"$work/image/serve" <<'EOF'
#!/bin/sh
# What it may call, and what not: another function's way in, and the platform itself.
mkdir /tmp/www
for url in http://example.com/ http://example.org/ http://goodshed:8070/v2/ http://roundhouse:8090/metrics; do
  if wget -T 10 -qO /dev/null $url; then echo yes; else echo no; fi
done >/tmp/www/index.html
id -u >>/tmp/www/index.html
ln -s /cgi-bin /tmp/www/cgi-bin
exec httpd -f -p "$PORT" -h /tmp/www
EOF
# An answer that is written bit by bit. It is in the image, as nothing in a function's /tmp can be run.
cat >"$work/image/slow" <<'EOF'
#!/bin/sh
printf 'Content-Type: text/event-stream\r\n\r\n'
for n in 1 2 3; do printf 'data: %s\n\n' "$n"; sleep 1; done
EOF
# Another answer each time, which may be kept.
cat >"$work/image/once" <<'EOF'
#!/bin/sh
printf 'Content-Type: text/plain\r\nCache-Control: max-age=600\r\n\r\n'
cat /proc/sys/kernel/random/uuid
EOF
chmod 755 "$work/image/serve" "$work/image/slow" "$work/image/once"
printf 'FROM busybox:1.37\nCOPY serve /serve\nCOPY slow once /cgi-bin/\nCMD ["/serve"]\n' >"$work/image/Dockerfile"
trainset token --for goodshed | sudo docker login localhost:8070 -u token --password-stdin
sudo docker build --quiet --tag localhost:8070/default/caller:v1 "$work/image"
sudo docker push --quiet localhost:8070/default/caller:v1
sudo docker logout localhost:8070
sudo docker image rm localhost:8070/default/caller:v1
cat >"$work/image/caller.yaml" <<'EOF'
kind: Function
tenant: default
name: caller
runtime: container
code: caller:v1
timeout: 60s
allow_http: ["http://example.com", "http://goodshed:8070"]
container: { idle_after: 5s }
EOF
(cd "$work/image" && yard "$version" apply -f caller.yaml) || fail "the function was not taken"
call_it() {
  curl -s -o "$work/answer" -w '%{http_code} %{time_total}' http://127.0.0.1:8090/functions/caller \
    -H "Marshalyard-Token: $(trainset token --for roundhouse)"
}
called() {
  for _ in $(seq 30); do
    read -r code time < <(call_it; echo)
    [ "$code" = 200 ] && return
    sleep 1
  done
  fail "the function in a container got $code: $(cat "$work/answer")"
}
called
echo "answered after $time s"
[ "$(head -4 "$work/answer" | tr '\n' ' ')" = "yes no no no " ] || fail "it could call: $(cat "$work/answer")"
[ "$(tail -1 "$work/answer")" -ge 20000 ] || fail "it runs as $(tail -1 "$work/answer")"
functions() { sudo docker ps --all --quiet --filter label=marshalyard.turntable=marshalyard-home; }
[ "$(functions | wc -l)" = 1 ] || fail "not one instance"
for _ in $(seq 60); do [ -z "$(functions)" ] && break; sleep 1; done
[ -z "$(functions)" ] || fail "it still runs although nobody calls it"
# What it wrote says which container it was.
yard "$version" logs function/caller | tee "$work/lines"
grep -Eq "^[0-9:.]+  #[0-9a-f]{4}  wget: " "$work/lines" || fail "its lines do not say where they are from"
# It cost memory also while nobody called it.
for _ in $(seq 60); do
  yard "$version" usage >"$work/said" && grep -Eq "^function/caller .* GiB hours of memory$" "$work/said" && break
  sleep 1
done
grep -Eq "^function/caller .* GiB hours of memory$" "$work/said" || { cat "$work/said"; fail "what it cost was not counted"; }
# One that is to stay warm is there without a call.
sed -i 's/idle_after: 5s/idle_after: 5s, min_instances: 1/' "$work/image/caller.yaml"
(cd "$work/image" && yard "$version" apply -f caller.yaml) || fail "it cannot be kept warm"
for _ in $(seq 60); do [ -n "$(functions)" ] && break; sleep 1; done
sleep 12
[ "$(functions | wc -l)" = 1 ] || fail "none is kept warm"
# Docker makes its socket anew when it starts, and the containers.
sudo systemctl restart docker
for _ in $(seq 60); do curl -sf http://127.0.0.1:8090/readyz >/dev/null && break; sleep 1; done
called
# The same behind gVisor. It is refused while that is not installed, and nothing changes.
sudo sed -i 's/turntable: { enabled: true }/turntable: { enabled: true, config: { engine: { runtime: runsc } } }/' "$settings"
if sudo setsid --wait trainset up 2>"$work/said"; then fail "it took a runtime that is not there"; fi
grep -q "gVisor is missing" "$work/said" || { cat "$work/said"; fail "it does not say what is missing"; }
called
if tests/type.py "[y/N] " n sudo trainset up; then fail "it went on without gVisor"; fi
if command -v runsc; then fail "gVisor was installed after a no"; fi
tests/type.py "[y/N] " y sudo trainset up
called
# It is the tested one, so there is nothing to ask.
sudo setsid --wait trainset up 2>&1 | tee "$work/said"
if grep gVisor "$work/said"; then fail "it is not content with its own gVisor"; fi
# An older one still is a wall. It says so, and goes on.
sudo mv /usr/local/bin/runsc /usr/local/bin/runsc.new
printf '#!/bin/sh\necho "runsc version release-20200101.0"\n' | sudo tee /usr/local/bin/runsc >/dev/null
sudo chmod 755 /usr/local/bin/runsc
sudo setsid --wait trainset up 2>&1 | tee "$work/said"
grep -q "gVisor 20200101.0 is installed" "$work/said" || fail "it does not say that gVisor is old"
sudo mv /usr/local/bin/runsc.new /usr/local/bin/runsc
echo "with gVisor, answered after $time s"
[ "$(head -4 "$work/answer" | tr '\n' ' ')" = "yes no no no " ] || fail "with gVisor, it could call: $(cat "$work/answer")"
sudo docker inspect --format '{{.HostConfig.Runtime}}' $(functions) | grep -qx runsc || fail "it does not run with gVisor"
sudo cp "$work/without.yaml" "$settings"
sudo trainset up
[ -z "$(functions)" ] || fail "a function runs on without turntable"
[ -z "$(sudo docker network ls --quiet --filter label=marshalyard.turntable=marshalyard-home)" ] || fail "its network is left"
[ "$(running | wc -l)" = 7 ] || fail "turntable still runs"
(cd "$work/image" && yard "$version" delete function/caller) || fail "the function was not deleted"
for _ in $(seq 60); do [ "$(send 1)" = 202 ] && break; sleep 1; done

step "opened, others reach it over TLS and nothing more"
sudo cp "$settings" "$work/closed.yaml"
# Some of GitHub's machines have a program of their own on port 443, which `up` refuses to share.
taken=$(sudo ss -Hltn | awk '{print $4}' | grep -E ':(443|8443)$' || true)
port=443
case $taken in *:443*) port=4443 ;; esac
echo "pointsman and gatehouse are opened on port $port"
yard_at=https://yard.internal:$port shop=https://shop.internal:$port
# As another machine would: by a name, and not over 127.0.0.1, for which Docker checks no certificate.
address=$(hostname -I | awk '{print $1}')
echo "$address yard.internal" | sudo tee -a /etc/hosts >/dev/null
# An API from a document, which gatehouse gets a copy of.
cat >"$work/api.yaml" <<'EOF'
openapi: 3.1.0
info: { title: Orders, version: "1" }
paths:
  /total:
    post:
      operationId: total
      x-marshalyard: { function: order-total, access: public }
      parameters:
        - { name: n, in: query, schema: { type: integer } }
      requestBody: { required: true, content: { application/json: {} } }
EOF
# A route of the API gateway to the function, at a name of its own.
echo "$address shop.internal" | sudo tee -a /etc/hosts >/dev/null
sudo tee -a "$settings" >/dev/null <<EOF
open:
  address: yard.internal
  components: [goodshed, pointsman, gatehouse]
  ports: { pointsman: $port, gatehouse: $port }
components:
  gatehouse:
    config:
      hosts: { shop.internal: { tenant: default } }
      tenants:
        default:
          routes:
            total: { host: shop.internal, path: /total, to: order-total, access: public }
            mine: { host: shop.internal, path: /mine, to: order-total, access: stationmaster }
          apis:
            orders: { host: shop.internal, path: /api, spec: '$work/api.yaml' }
EOF
sudo trainset up | tee "$work/said"
grep -q "$yard_at" "$work/said" || fail "it did not say where pointsman is"
[ "$(running | wc -l)" = 8 ] || fail "the proxy does not run"
reach() { curl -s --cacert $yard/ca.crt -o /dev/null -w '%{http_code}' --path-as-is "$@"; }
for path in /metrics /readyz /healthz /v2/../metrics; do
  for at in "$yard_at" https://yard.internal:8443; do
    [ "$(reach "$at$path")" = 404 ] || fail "$at$path can be reached"
  done
done
[ "$(reach -d '{}' "$yard_at/events")" = 401 ] || fail "an event without a token was not refused"
[ "$(reach https://yard.internal:8443/v2/)" = 401 ] || fail "goodshed let a stranger in"
# As a browser would: a function at its own name, over TLS.
answer=$(curl -s --cacert $yard/ca.crt -H 'content-type: application/json' \
  -d '{"items":[{"price":5,"quantity":2}]}' "$shop/total")
echo "$answer" | grep -q '"total":10' || fail "the function did not answer through gatehouse: $answer"
answer=$(curl -s --cacert $yard/ca.crt -H 'content-type: application/json' \
  -d '{"items":[{"price":5,"quantity":2}]}' "$shop/api/total?n=1")
echo "$answer" | grep -q '"total":10' || fail "the function did not answer through the API: $answer"
[ "$(reach -H 'content-type: application/json' -d '{}' "$shop/api/total?n=x")" = 400 ] \
  || fail "a parameter that does not fit was let through"
# A change of the document is taken while gatehouse runs, and a bad one is refused before it gets there.
began() { sudo docker inspect --format '{{.State.StartedAt}}' "$(sudo docker ps --quiet --filter label=com.docker.compose.service=gatehouse)"; }
before=$(began)
sed -i 's|/total:|/sum:|; s|application/json: {}|application/json: { schema: { type: object, required: [items] } }|' "$work/api.yaml"
sudo trainset up
[ "$(began)" = "$before" ] || fail "gatehouse was restarted for a change of a document"
[ "$(reach -H 'content-type: application/json' -d '{}' "$shop/api/total")" = 404 ] \
  || fail "the old path of the API is still served"
[ "$(reach -H 'content-type: application/json' -d '{}' "$shop/api/sum")" = 400 ] \
  || fail "a body that does not fit was let through"
[ "$(reach -H 'content-type: application/json' -d '{"items":[{"price":5,"quantity":2}]}' "$shop/api/sum")" = 200 ] \
  || fail "the function did not answer at its new path"
cp "$work/api.yaml" "$work/good.yaml"
echo 'webhooks: {}' >>"$work/api.yaml"
if sudo trainset up; then fail "a document that gatehouse refuses was taken"; fi
[ "$(reach -H 'content-type: application/json' -d '{"items":[{"price":5,"quantity":2}]}' "$shop/api/sum")" = 200 ] \
  || fail "a refused document changed what is served"
mv "$work/good.yaml" "$work/api.yaml"
[ "$(reach "$shop/mine")" = 401 ] || fail "a private route let a stranger in"

# The same with yard, which is told first, so that `up` changes from one to the other.
declared=$work/declared
mkdir "$declared" && cp "$work/api.yaml" "$declared/orders.yaml"
cat >"$declared/host.yaml" <<'EOF'
kind: Host
name: shop.internal
tenant: default
EOF
cat >"$declared/shop.yaml" <<'EOF'
kind: Route
tenant: default
name: private
host: shop.internal
path: /private
to: order-total
access: stationmaster
---
kind: Api
tenant: default
name: orders
host: shop.internal
path: /declared
spec: ./orders.yaml
EOF
declare_it() { (cd "$declared" && yard "$version" apply -f "$1"); }
order_at() { reach -H 'content-type: application/json' -d '{"items":[{"price":5,"quantity":2}]}' "$shop$1"; }
# Waits until an order to this path is answered with this.
orders() {
  for _ in $(seq 60); do
    [ "$(order_at "$2")" = "$1" ] && return
    sleep 1
  done
  fail "an order to $2 did not get $1"
}
for file in host.yaml shop.yaml; do
  if declare_it $file >"$work/said"; then fail "it was live before gatehouse was told"; fi
  grep -q "gatehouse is not connected" "$work/said" || { cat "$work/said"; fail "it does not say why it waits"; }
done
sudo cp "$work/closed.yaml" "$settings"
sudo tee -a "$settings" >/dev/null <<EOF
open:
  address: yard.internal
  components: [goodshed, pointsman, gatehouse]
  ports: { pointsman: $port, gatehouse: $port }
EOF
sudo trainset up
[ "$(reach "$shop/mine")" = 404 ] || fail "a route that is not in the file any more is still served"
declare_it host.yaml || fail "the host was not taken"
declare_it shop.yaml || fail "the routes were not taken"
orders 200 /declared/sum
orders 401 /private
before=$(began)
sed -i 's|/sum:|/add:|' "$declared/orders.yaml"
declare_it shop.yaml || fail "the new version of the API was not taken"
orders 200 /declared/add
[ "$(order_at /declared/sum)" = 404 ] || fail "the old path of the declared API is still served"
echo 'webhooks: {}' >>"$declared/orders.yaml"
declare_it shop.yaml || true
sleep 5
[ "$(order_at /declared/add)" = 200 ] || fail "a bad version of the API changed what is served"
[ "$(began)" = "$before" ] || fail "gatehouse was restarted for something that was declared"
# A route for the users of an application. With a token that nobody signed, 401 says that gatehouse has the keys of a real
# provider, and 503 that it could not fetch them.
cat >"$declared/users.yaml" <<'EOF'
kind: Route
tenant: default
name: users
host: shop.internal
path: /users
to: order-total
access: { jwt: { issuer: https://token.actions.githubusercontent.com, audience: shop } }
EOF
declare_it users.yaml || fail "the route for users was not taken"
made_up=$(printf '{"alg":"RS256","kid":"none"}' | base64 -w0 | tr -d =).$(printf '{"sub":"x"}' | base64 -w0 | tr -d =).AAAA
for _ in $(seq 30); do
  code=$(reach -H "authorization: Bearer $made_up" "$shop/users")
  [ "$code" = 401 ] && break
  sleep 2
done
[ "$code" = 401 ] || fail "a token that nobody signed got $code"
[ "$(reach "$shop/users")" = 401 ] || fail "a user without a token was let in"
# A key for a program of someone else. `yard` makes it, and the file has only its hash.
(cd "$declared" && yard "$version" new-key partner) >"$declared/key.yaml" 2>"$work/key" || fail "no key was made"
key=$(grep -o 'yard_[0-9a-f]*' "$work/key")
if grep -q "${key#yard_}" "$declared/key.yaml"; then fail "the key itself is in the file"; fi
cat >>"$declared/key.yaml" <<'EOF'
rate: 2/h
---
kind: Route
tenant: default
name: partner
host: shop.internal
path: /partner
to: order-total
access: key
EOF
declare_it key.yaml || fail "the key was not taken"
with_key() {
  reach -H "x-api-key: $1" -H 'content-type: application/json' -d '{"items":[{"price":5,"quantity":2}]}' "$shop/partner"
}
[ "$(order_at /partner)" = 401 ] || fail "a program without a key was let in"
[ "$(with_key "yard_$(printf %064d 0)")" = 401 ] || fail "a made-up key was let in"
for expected in 200 200 429; do
  code=$(with_key "$key")
  [ "$code" = $expected ] || fail "with the key it got $code and not $expected"
done
yard "$version" delete key/partner || fail "the key was not deleted"
[ "$(with_key "$key")" = 401 ] || fail "a deleted key still lets in"
yard "$version" delete route/partner || fail "the route was not deleted"
# A webhook: answered at once, and an event for the subscription to `order.*`. It is larger than an event may be without
# gatehouse.
cat >"$declared/hook.yaml" <<'EOF'
kind: Route
tenant: default
name: hook
host: shop.internal
path: /hooks/*
event: { type: order.received }
access: public
EOF
declare_it hook.yaml || fail "the webhook was not taken"
hook() { reach -H "content-type: $1" --data-binary "@$work/hook.json" "$shop/hooks/orders"; }
printf '{"items":[{"price":5,"quantity":2}],"note":"%s"}' "$(head -c 200000 /dev/zero | tr '\0' x)" >"$work/hook.json"
for _ in $(seq 60); do code=$(hook application/json) && [ "$code" != 404 ] && break; sleep 1; done
[ "$code" = 202 ] || fail "the webhook got $code"
before=$(calls)
[ "$(hook application/json)" = 202 ] || fail "the second webhook was not taken"
for _ in $(seq 60); do [ "$(calls)" -gt "$before" ] && break; sleep 1; done
[ "$(calls)" -gt "$before" ] || fail "the webhook did not reach the function"
echo '{"order":42}' >"$work/hook.json"
# The same event reaches whoever listens, without a function: gatehouse, pointsman, gatehouse, and the proxy.
cat >"$declared/news.yaml" <<'EOF'
kind: Subscription
tenant: default
name: news
match: { type: order.received }
to: { channel: news }
---
kind: Route
tenant: default
name: news
host: shop.internal
path: /news
channel: all
access: public
EOF
declare_it news.yaml || fail "the channel was not taken"
curl -sN --max-time 60 --cacert $yard/ca.crt "$shop/news" |
  while read -r line; do echo "$(date +%s%3N) $line"; done >"$work/news" &
listener=$!
for _ in $(seq 30); do grep -q ' retry:' "$work/news" && break; sleep 1; done
grep -q ' retry:' "$work/news" || fail "nobody can listen to the channel"
sent=$(date +%s%3N)
[ "$(hook application/json)" = 202 ] || fail "the third webhook was not taken"
for _ in $(seq 20); do grep -q ' data: {"order":42}' "$work/news" && break; sleep 1; done
kill "$listener" || true
cat "$work/news"
grep -q ' event: order.received' "$work/news" || fail "the event did not reach who listens"
grep -q ' data: {"order":42}' "$work/news" || fail "the event came without its data"
echo "from the webhook to the browser: $(($(grep ' event: ' "$work/news" | head -1 | cut -d' ' -f1) - sent)) ms"
for gone in subscription/news route/news; do yard "$version" delete $gone || fail "$gone was not deleted"; done
# A small one, as the answer comes before the body has been read.
echo '{}' >"$work/hook.json"
[ "$(hook application/cloudevents+json)" = 415 ] || fail "a stranger could write the event itself"
[ "$(reach "$shop/metrics")" = 404 ] || fail "gatehouse's metrics can be reached"
if curl -s --cacert $yard/ca.crt --resolve "nobody.internal:$port:$address" "https://nobody.internal:$port/"; then
  fail "a certificate was made for a name that nothing serves"
fi
# What a function writes bit by bit arrives like that, through roundhouse, gatehouse and the proxy.
sudo cp "$settings" "$work/opened.yaml"
printf 'components:\n  turntable: { enabled: true }\n' | sudo tee -a "$settings" >/dev/null
sudo trainset up
cat >"$declared/slow.yaml" <<'EOF'
kind: Function
tenant: default
name: slow
runtime: container
code: caller:v1
timeout: 60s
---
kind: Route
tenant: default
name: slow
host: shop.internal
path: /cgi-bin/slow
to: slow
access: public
stream: true
---
kind: Route
tenant: default
name: once
host: shop.internal
path: /cgi-bin/once
to: slow
access: public
cache: { max: 10m }
EOF
declare_it slow.yaml || fail "the route that streams was not taken"
for _ in $(seq 30); do code=$(reach "$shop/cgi-bin/slow") && [ "$code" = 200 ] && break; sleep 1; done
[ "$code" = 200 ] || fail "the route that streams got $code"
curl -sN --cacert $yard/ca.crt "$shop/cgi-bin/slow" |
  while read -r line; do case $line in data:*) echo "$(date +%s%3N) $line" ;; esac; done | tee "$work/pieces"
[ "$(wc -l <"$work/pieces")" = 3 ] || fail "not all pieces arrived"
took=$(($(tail -1 "$work/pieces" | cut -d' ' -f1) - $(head -1 "$work/pieces" | cut -d' ' -f1)))
[ "$took" -ge 1500 ] || fail "the pieces arrived together, within $took ms"
# An answer that may be kept is given again, until there is a new version of the function.
once() { curl -s --cacert $yard/ca.crt "$shop/cgi-bin/once"; }
for _ in $(seq 30); do kept=$(once); [ "$(once)" = "$kept" ] && break; sleep 1; done
case $kept in ????????-*) ;; *) fail "the route with a cache said $kept" ;; esac
[ "$(once)" = "$kept" ] || fail "the answer was not kept"
sed -i 's/timeout: 60s/timeout: 50s/' "$declared/slow.yaml"
declare_it slow.yaml || fail "the new version was not taken"
for _ in $(seq 60); do
  now=$(once)
  case $now in "$kept") sleep 1 ;; ????????-*) break ;; *) sleep 1 ;; esac
done
case $now in "$kept") fail "the answer of the old version is still given" ;; ????????-*) ;; *) fail "the new version said $now" ;; esac
for gone in route/slow route/once function/slow; do yard "$version" delete $gone || fail "$gone was not deleted"; done
sudo cp "$work/opened.yaml" "$settings"
sudo trainset up
sudo install -D -m 644 $yard/ca.crt /etc/docker/certs.d/yard.internal:8443/ca.crt
trainset token --for goodshed | sudo docker login yard.internal:8443 -u token --password-stdin
# A layer of some size that does not compress.
mkdir "$work/layer" && head -c 200000000 /dev/urandom >"$work/layer/large"
printf 'FROM scratch\nCOPY large /\n' >"$work/layer/Dockerfile"
image=yard.internal:8443/default/large:v1
sudo docker build --quiet --tag $image "$work/layer"
sudo docker push --quiet $image
sudo docker image rm $image
sudo docker pull --quiet $image
sudo docker image rm $image
sudo docker logout yard.internal:8443
sudo rm -r /etc/docker/certs.d/yard.internal:8443
sudo cp "$work/closed.yaml" "$settings"
sudo trainset up
[ "$(running | wc -l)" = 7 ] || fail "the proxy still runs"
[ ! -e $yard/ca.crt ] || fail "the certificate is still offered"
open=$(sudo ss -Hltn | awk '{print $4}' | grep -E ':(443|4443|8443)$' || true)
[ "$open" = "$taken" ] || fail "still open: $open"
sudo sed -i '/ yard.internal$/d; / shop.internal$/d' /etc/hosts
before=$(running)

step "installing it again changes nothing"
before=$(running)
sudo trainset plan | grep -q "Everything is as the file says" || fail "there is something to change"
setsid --wait sh -c "$piped"
[ "$(running)" = "$before" ] || fail "something was started again"

step "a mistake changes nothing"
sudo cp "$settings" "$work/good.yaml"
echo 'components: { roundhouse: { config: { functions: { f: { runtime: wasp } } } } }' | sudo tee "$settings" >/dev/null
if sudo trainset up; then fail "it took a mistake"; fi
[ "$(running)" = "$before" ] || fail "something was started again"
sudo cp "$work/good.yaml" "$settings"

step "after Docker is restarted, as after a restart of the machine"
sudo systemctl restart docker
for _ in $(seq 60); do curl -sf http://127.0.0.1:8080/readyz >/dev/null && break; sleep 1; done
for _ in $(seq 60); do code=$(send 2) && [ "$code" = 202 ] && break; sleep 1; done
[ "$code" = 202 ] || fail "after the restart, an event got $code"
answers 1

step "a component that is gone is put back"
sudo docker rm --force marshalyard-home-goodshed-1
if sudo trainset status; then fail "status did not notice"; fi
sudo trainset up
[ "$(running | wc -l)" = 7 ] || fail "not all of them run"

step "memory at rest"
sudo docker stats --no-stream --format '{{.Name}} {{.MemUsage}}'
ps -C dockerd,containerd,containerd-shim-runc-v2,docker-proxy -o comm=,rss= | awk '{a[$1]+=$2} END {for (n in a) print n, int(a[n]/1024) " MiB"}'

step "down lasts, and up starts it again"
sudo trainset down
[ -z "$(running)" ] || fail "something still runs"
sudo systemctl restart docker
sleep 3
[ -z "$(running)" ] || fail "something was started by Docker"
sudo trainset up
answers 0
[ "$(send 3)" = 202 ] || fail "the event was not accepted"
answers 1

step "a backup brings everything back"
station PUT policy/no-events \
  '{"statements":[{"effect":"deny","actions":["pointsman:SendEvent"],"resources":["pointsman:default:*"]}]}' >/dev/null
admins_have '["admin","no-events"]'
sends 403 4
time sudo trainset backup
[ "$(running | wc -l)" = 7 ] || fail "not all of them run after the backup"
# Changed after the backup, so the restore has to undo it.
admins_have '["admin"]'
sends 202 4
sudo sh -c "mv $yard/backups/home-*.tar $work/backup.tar && rmdir $yard/backups"
[ "$(sudo stat -c %u:%a "$work/backup.tar")" = 0:600 ] || fail "others can read the backup"
tests/type.py "to go on: " home sudo trainset remove --data
[ ! -e $yard ] && [ ! -e "$settings" ] || fail "something is left"
sudo trainset restore "$work/backup.tar"
[ "$(sudo stat -c %u:%a $yard/data/goodshed)" = 65532:700 ] || fail "wrong owner of the data"
sudo trainset plan | grep -q "Everything is as the file says" || fail "there is something to change"
# As it was when the backup was made, also in pointsman, which has a copy of the policies of its own.
sends 403 5
# And gatehouse serves what was declared. Without a token, so the function is not called.
for _ in $(seq 60); do
  code=$(curl -s -o /dev/null -w '%{http_code}' -H 'host: shop.internal' http://127.0.0.1:8040/private)
  [ "$code" = 401 ] && break
  sleep 1
done
[ "$code" = 401 ] || fail "after the restore, a declared route got $code"
# And pointsman still hears of what changes now.
admins_have '["admin"]'
sends 202 6
answers 1

step "remove keeps the data and what others made"
sudo docker run --detach --name neighbour --volume beside:/data ghcr.io/oras-project/oras:v1.5.0 serve >/dev/null 2>&1 || true
sudo trainset down
keys=$(sudo sh -c "cd $yard/data && sha256sum */*.key")
# Settings that someone has written stay.
echo '# mine' | sudo tee -a "$settings" >/dev/null
sudo trainset remove
[ -z "$(sudo docker ps --all --quiet --filter label=com.docker.compose.project=marshalyard-home)" ] || fail "containers are left"
[ -z "$(sudo docker network ls --quiet --filter name=marshalyard)" ] || fail "the network is left"
[ -n "$(sudo docker ps --all --quiet --filter name=neighbour)" ] || fail "it removed another container"
sudo docker volume inspect beside >/dev/null || fail "it removed a volume"
[ "$(sudo sh -c "cd $yard/data && sha256sum */*.key")" = "$keys" ] || fail "the keys are not as they were"
[ -e "$settings" ] || fail "the settings were removed, though someone wrote them"
sudo trainset up
[ "$(send 4)" = 202 ] || fail "the event was not accepted after it came back"
answers 1

step "the data goes only with its name"
if setsid --wait sudo trainset remove --data; then fail "it asked nobody"; fi
if tests/type.py "to go on: " yes sudo trainset remove --data; then fail "it took another name"; fi
[ "$(running | wc -l)" = 7 ] || fail "something was stopped"
echo WORD=hush | sudo tee /etc/marshalyard/own.env >/dev/null
tests/type.py "to go on: " home sudo trainset remove --data | tee "$work/said"
[ ! -e $yard ] && [ "$(ls /etc/marshalyard)" = own.env ] || fail "it left too much, or too little"
grep "/etc/marshalyard/own.env is still there" "$work/said"
[ -e "$HOME/.config/marshalyard/operator.key" ] || fail "the key of its owner is gone"
sudo docker volume inspect beside >/dev/null || fail "it removed a volume"

step "an update from an older release, with a function in it"
# Its set has an older signalbox, which knows no subscriptions, and pointsman does not listen to it yet.
older=https://github.com/marshalyard/trainset/releases/download/v0.5.0
curl -fsSL "$older/install.sh" | TRAINSET_DOWNLOAD=$older sh
order=$work/roundhouse/examples/order-total/target/wasm32-wasip2/release
sed '/^---$/,$d' "$order/shop.yaml" >"$order/function.yaml"
(cd "$order" && yard 0.2.0 apply -f function.yaml) || fail "the older release could not declare it"
# The program of this release, as `update` would put it in place.
tar -xzf "$release"/trainset-*-"$(uname -m)"-linux.tar.gz -C "$work" --strip-components 1
sudo install -m 0755 "$work/trainset" /usr/local/bin/trainset
sudo env TRAINSET_DOWNLOAD="$TRAINSET_DOWNLOAD" trainset update | tee "$work/said"
grep -q "instead of 0.2.0" "$work/said" || fail "signalbox was not updated"
grep -q "The data from before is in $yard/backups/" "$work/said" || fail "there was no backup"
sudo trainset status
version=$(sed -n '/^signalbox:/{n;s/.*version: //p;}' set.yaml)
# The function is still there, and now events can reach it.
(cd "$order" && yard "$version" apply -f shop.yaml) || fail "yard could not subscribe after the update"
# The new versions say how they are, to a signalbox that has taken over the database of the old one.
for _ in $(seq 60); do yard "$version" status >/dev/null 2>&1 && break; sleep 1; done
yard "$version" status || fail "not every component is ready after the update"
[ "$(send 7)" = 202 ] || fail "the event was not accepted after the update"
answers 1
sudo env TRAINSET_DOWNLOAD="$TRAINSET_DOWNLOAD" trainset update | grep -q "Everything is up to date" ||
  fail "a second update changed something"

step "deleting a tenant removes what it had, and nothing of another"
owner() {
  curl -sf -o /dev/null -X "$1" "http://127.0.0.1:8060/v1/$2" \
    -H "Marshalyard-Token: $(trainset token --for stationmaster)" ${3:+-d "$3"}
}
shop_send() {
  curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8080/tenants/shop/events \
    -H "Marshalyard-Token: $(trainset token --for pointsman)" -H 'content-type: application/json' \
    -H 'ce-specversion: 1.0' -H "ce-id: $1" -H 'ce-source: /shop' -H 'ce-type: order.created' -d "$2"
}
# What is kept on disk for the tenant `shop`.
kept() {
  sudo find $yard/data -path "$yard/data/goodshed/tenants/shop" -o -path "$yard/data/pointsman/*/shop@*" \
    -o -path "$yard/data/logbook/tenants/shop"
}
owner PUT tenant/shop '{}'
sed 's/tenant: default/tenant: shop/' "$order/shop.yaml" >"$order/tenant-shop.yaml"
for _ in $(seq 30); do (cd "$order" && yard "$version" apply -f tenant-shop.yaml) && break; sleep 1; done
# One that the function takes, and one that it fails on, which pointsman keeps to try again.
for _ in $(seq 60); do code=$(shop_send 1 '{"items":[]}') && [ "$code" = 202 ] && break; sleep 1; done
[ "$code" = 202 ] || fail "an event for the tenant got $code"
[ "$(shop_send 2 'not an order')" = 202 ] || fail "the event that will fail was not accepted"
for _ in $(seq 60); do
  # Its code, and the files of its destination.
  { kept | grep -q goodshed && kept | grep -Eq '/(retry|dead)/shop@'; } && break
  sleep 1
done
kept | grep -q goodshed || fail "goodshed keeps nothing of the tenant"
kept | grep -Eq '/(retry|dead)/shop@' || fail "pointsman keeps nothing of the tenant"

# A function with just the memory that it starts with, so that a large body makes it fail. What roundhouse says about
# that is a line of the tenant.
sed '/^---$/,$d; s/^name: .*/name: broken/' "$order/tenant-shop.yaml" >"$order/broken.yaml"
echo 'memory: 1088KiB' >>"$order/broken.yaml"
head -c 60000 /dev/zero | tr '\0' x >"$work/large"
(cd "$order" && yard "$version" apply -f broken.yaml) || fail "yard could not declare the broken function"
for _ in $(seq 60); do
  curl -s -o /dev/null http://127.0.0.1:8090/tenants/shop/functions/broken \
    -H "Marshalyard-Token: $(trainset token --for roundhouse)" --data-binary "@$work/large"
  (cd "$order" && yard "$version" logs --tenant shop) >"$work/lines" || true
  # Each component sends its lines by itself, so goodshed's about the push can come after roundhouse's.
  grep -q "function/broken" "$work/lines" && grep -q "pushed " "$work/lines" && break
  sleep 1
done
grep -q "function/broken" "$work/lines" || { cat "$work/lines"; fail "no line of the failed call can be read"; }
kept | grep -q logbook || fail "logbook keeps nothing of the tenant"

# The components say their own lines there too. What one says before stationmaster knows it is lost, so these
# are the two that logbook knows without being told.
logbook=$(sudo docker ps -q --filter label=com.docker.compose.service=logbook)
sudo docker exec "$logbook" /usr/local/bin/logbook read /var/lib/logbook --installation >"$work/own" ||
  fail "the lines of the installation cannot be read"
for name in stationmaster logbook; do
  grep -q "stationmaster::component/$name" "$work/own" ||
    { cat "$work/own"; fail "there is no line of $name"; }
done
# A push is a line of the tenant.
grep -q "pushed " "$work/lines" || { cat "$work/lines"; fail "goodshed's line about the push is not there"; }

# Lines can be deleted. roundhouse may still be sending what the last calls said.
sleep 5
grep -q "wasm" "$work/lines" || { cat "$work/lines"; fail "the line does not say why the call failed"; }
(cd "$order" && yard "$version" logs delete function/broken --tenant shop --since 1h --until 0s) >"$work/said" ||
  fail "the lines were not deleted"
grep -Eq "^deleted [1-9][0-9]* lines?$" "$work/said" || { cat "$work/said"; fail "it does not say how many went"; }
(cd "$order" && yard "$version" logs function/broken --tenant shop) >"$work/lines" || fail "the lines cannot be read"
if grep -q "wasm" "$work/lines"; then cat "$work/lines"; fail "a deleted line is still there"; fi
grep -q "deleted by stationmaster::account/owner" "$work/lines" || { cat "$work/lines"; fail "it is not written down"; }

stationmaster=$(sed -n '/^stationmaster:/{n;s/.*version: //p;}' "$here/set.yaml")
echo shop | timeout 180 sudo docker run --rm --interactive --network host --user "$(id -u):$(id -g)" \
  -v "$HOME/.config/marshalyard/operator.key:/key:ro" -e STATIONMASTER_KEY=/key \
  -e STATIONMASTER_ACCOUNT=stationmaster::account/owner \
  "ghcr.io/marshalyard/stationmaster:$stationmaster" delete tenant shop | tee "$work/said" ||
  fail "the tenant was not deleted"
grep -q "^deleted      shop$" "$work/said" || fail "it does not say that the tenant is deleted"
[ -z "$(kept)" ] || fail "something of the tenant is left: $(kept)"
[ "$(shop_send 3 '{"items":[]}')" != 202 ] || fail "an event for the deleted tenant was accepted"
if owner PUT tenant/shop '{}'; then fail "the name was used again"; fi
(cd "$order" && yard "$version" get function --tenant default) | grep -q order-total ||
  fail "the function of another tenant is gone"
[ "$(send 8)" = 202 ] || fail "an event of another tenant was not accepted"
answers 2
sudo trainset status

echo; echo "ok"
