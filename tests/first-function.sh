#!/usr/bin/env bash
# The commands of https://marshalyard.github.io/docs/first-function.html, which must stay the same in both.
# `tests/end-to-end.sh` runs them.

git clone --quiet --depth 1 --branch v0.11.0 https://github.com/marshalyard/roundhouse
cd roundhouse/examples/order-total
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
cd target/wasm32-wasip2/release

yard() {
  sudo docker run --rm --network host --user "$(id -u):$(id -g)" -v "$PWD:/work:ro" -w /work \
    -v "$HOME/.config/marshalyard/operator.key:/key:ro" -e STATIONMASTER_KEY=/key \
    -e STATIONMASTER_ACCOUNT=stationmaster::account/owner \
    --entrypoint /usr/local/bin/yard ghcr.io/marshalyard/signalbox:0.14.0 "$@"
}

cat >shop.yaml <<'YAML'
kind: Function
tenant: default
name: order-total
runtime: wasm
code: ./order-total.wasm
---
kind: Subscription
tenant: default
name: orders
match: { type: "order.*" }
to: order-total
YAML
yard apply -f shop.yaml

curl http://localhost:8090/functions/order-total \
  -H "Marshalyard-Token: $(trainset token --for roundhouse)" \
  -d '{"items":[{"price":5,"quantity":2}]}'

curl -i http://localhost:8080/events \
  -H "Marshalyard-Token: $(trainset token --for pointsman)" -H 'Content-Type: application/json' \
  -H 'Ce-Specversion: 1.0' -H 'Ce-Id: 1' -H 'Ce-Source: /shop' -H 'Ce-Type: order.created' \
  -d '{"items":[{"price":5,"quantity":2}]}'

curl -s http://localhost:8090/metrics | grep roundhouse_calls_total

# Whoever reads the page takes this long to get here: the components say how they are every 15 s.
sleep 30
yard status
yard usage
yard logs function/order-total
