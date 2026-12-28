#!/usr/bin/env bash
# The commands of https://marshalyard.github.io/docs/first-function.html, which must stay the same in both.
# `tests/end-to-end.sh` runs them.

git clone --quiet --depth 1 --branch v0.11.0 https://github.com/marshalyard/roundhouse
cd roundhouse/examples/order-total
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
cd target/wasm32-wasip2/release

trainset token --for goodshed | sudo docker run --rm -i --network host -v "$PWD:/workspace" \
  ghcr.io/oras-project/oras:v1.5.0 push --plain-http --username token --password-stdin \
  --artifact-type application/wasm localhost:8070/default/order-total:v1 \
  order-total.wasm:application/wasm | tee pushed
digest=$(sed -n 's/^Digest: //p' pushed)

sudo tee /etc/marshalyard/trainset.yaml <<YAML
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
sudo trainset plan
sudo trainset up

curl http://localhost:8090/functions/order-total \
  -H "Marshalyard-Token: $(trainset token --for roundhouse)" \
  -d '{"items":[{"price":5,"quantity":2}]}'

curl -i http://localhost:8080/events \
  -H "Marshalyard-Token: $(trainset token --for pointsman)" -H 'Content-Type: application/json' \
  -H 'Ce-Specversion: 1.0' -H 'Ce-Id: 1' -H 'Ce-Source: /shop' -H 'Ce-Type: order.created' \
  -d '{"items":[{"price":5,"quantity":2}]}'

curl -s http://localhost:8090/metrics | grep roundhouse_calls_total
