# trainset

Part of [marshalyard](https://github.com/marshalyard), a small modular serverless platform.

A train set comes in one box: put the track together, and it runs. trainset puts marshalyard on one Linux machine with
one command, and keeps it as one file says.

> **Status: early.** `trainset up` and `trainset plan` work on a machine that has Docker. An installer, updates, backups
> and access from other machines come [later](#plan). The
> [design](https://marshalyard.github.io/docs/design/trainset.html) covers the whole.

## Use it

You need Linux, Docker with Docker Compose, and Rust 1.95 or newer to build it.

```sh
cargo build --release
sudo ./target/release/trainset up
```

It makes the keys, connects [stationmaster](https://github.com/marshalyard/stationmaster),
[goodshed](https://github.com/marshalyard/goodshed), [roundhouse](https://github.com/marshalyard/roundhouse) and
[pointsman](https://github.com/marshalyard/pointsman) with each other, and waits until each is ready.

| Command | |
|---|---|
| `trainset up` | makes the platform as the file says: installs, changes and repairs. Doing it again changes nothing |
| `trainset plan` | shows what `up` would change, and changes nothing |

## The file

`/etc/marshalyard/trainset.yaml` is made by the first `up`, with everything in it as a comment. This is
[the same one](trainset.example.yaml). `config` of a component takes any setting of the component's own file:

```yaml
components:
  goodshed:
    memory: 1GiB
    config:
      limits: { tenant: 20GiB }
```

- **Sections are merged** with what trainset sets. Anything else, lists included, replaces it.
- **Three things are trainset's to decide:** `server.listen`, `storage.path` and `stationmaster`. Use `port` and `folder`
  instead.
- **Secrets** go in an `env_file` that nobody else can read, and `config` names them as `${NAME}`.
- **`enabled: false`** leaves a component out. Its data stays.

`up` lets every component check its new settings before it changes any. If one refuses them, everything stays as it was.
The exception is roundhouse when it or goodshed does not run yet, as it checks functions by fetching them: it is then
checked just before it starts. Then only the components that differ are restarted, one after the other. If one is not ready after 60 seconds, or
`TRAINSET_PATIENCE`, `up` stops there and shows what it wrote.

## Where everything is

| | |
|---|---|
| `/etc/marshalyard/trainset.yaml` | your settings; `TRAINSET_CONFIG` names another file |
| `/var/lib/marshalyard/generated/` | what trainset makes for Docker and the components. Changes there are undone by the next `up` |
| `/var/lib/marshalyard/data/` | what each component stores, with its private key |
| `~/.config/marshalyard/operator.key` | who you are to the platform. Whoever has it can do everything |

- **Only this machine can reach the platform.** Its ports are bound to `127.0.0.1`, which matters because ports that Docker
  opens [pass by some firewalls](https://docs.docker.com/engine/network/packet-filtering-firewalls/).
- **It runs without trainset.** `docker compose --file /var/lib/marshalyard/generated/compose.yaml ps` and Docker's other
  commands work as usual, and Docker starts everything again with the machine. `up` warns if Docker itself does not start then.
- **You are the account** `stationmaster::account/owner`: an operator, and an admin of the tenant `default`.
- **Without `sudo`** it works for someone who may use Docker, if `folder` and `TRAINSET_CONFIG` are theirs. The containers
  then run as that user.

## A first function

The platform starts empty. Push a WebAssembly component to goodshed with [ORAS](https://oras.land), name it in the file
with the digest that this prints, and say which events it gets. The
[example](trainset.example.yaml) has all three. [`tests/end-to-end.sh`](tests/end-to-end.sh) goes the whole way, from an empty
machine to an event that a function has answered.

## Tested together

[`set.yaml`](set.yaml) has the versions that belong to this one. Another `version` of a component works too, and gives a
warning.

## Plan

1. `up` and `plan`. Working.
2. An installer that also brings Docker, `status`, `down` and `remove`.
3. Backups and updates.
4. Access from other machines, with TLS.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
