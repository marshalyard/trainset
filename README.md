# trainset

Part of [marshalyard](https://github.com/marshalyard), a small modular serverless platform.

A train set comes in one box: put the track together, and it runs. trainset puts marshalyard on one Linux machine with
one command, and keeps it as one file says.

> **Status: early.** It installs the platform and changes, repairs and removes it. Updates and access from other
> machines come [later](#plan). The [design](https://marshalyard.github.io/docs/design/trainset.html) covers the whole.

## Use it

You need a Linux machine with systemd, x86_64 or ARM with 64 bits.

```sh
curl -fsSL https://github.com/marshalyard/trainset/releases/latest/download/install.sh | sh
```

[The script](install.sh) is short. It puts the program in `/usr/local/bin` after comparing its checksum, and runs `sudo
trainset up`. To do without it, download the program from the [releases](https://github.com/marshalyard/trainset/releases)
and do the same by hand. Then [run a first function](https://marshalyard.github.io/docs/first-function.html).

`up` makes the keys, connects [stationmaster](https://github.com/marshalyard/stationmaster),
[goodshed](https://github.com/marshalyard/goodshed), [signalbox](https://github.com/marshalyard/signalbox),
[roundhouse](https://github.com/marshalyard/roundhouse) and [pointsman](https://github.com/marshalyard/pointsman)
with each other, and waits until each is ready.

| Command | |
|---|---|
| `trainset up` | makes the platform as the file says: installs, changes and repairs. Doing it again changes nothing |
| `trainset plan` | shows what `up` would change, and changes nothing |
| `trainset status` | shows version, space used and health of each component. It fails if one is not ready |
| `trainset token --for <component>` | a token of the owner: for an hour for goodshed, to push with, and else for a minute |
| `trainset backup` | stops everything for a moment and copies it into one file below `/var/lib/marshalyard/backups/` |
| `trainset restore <file>` | brings a backup back, where there is no data yet, and starts it |
| `trainset down` | stops everything until the next `up` |
| `trainset remove` | removes the containers and generated files, and the settings if nobody changed them. With `--data` also the data, the components' keys and `trainset.yaml`, after you type the installation's name. It names your own files that stay, such as an `env_file` |

All but `token` need `sudo`.

**Docker** is installed by `up` if it is missing and you say yes, on Arch, Debian, Ubuntu and Fedora and what is made
from Arch or Ubuntu. You see the commands first. They are those of
[Docker's documentation](https://docs.docker.com/engine/install/), or Arch's own packages. Without a terminal, `up` only
shows them. It adds nobody to the group `docker`, as that is [the same as giving them root](https://docs.docker.com/engine/security/).
`remove` leaves Docker.

## Declare functions

`yard` pushes the code of a function to goodshed and declares the function, without touching `trainset.yaml`. It is
in the image of signalbox:

```sh
yard() {
  sudo docker run --rm --network host --user "$(id -u):$(id -g)" -v "$PWD:/work:ro" -w /work \
    -v "$HOME/.config/marshalyard/operator.key:/key:ro" -e STATIONMASTER_KEY=/key \
    -e STATIONMASTER_ACCOUNT=stationmaster::account/owner \
    --entrypoint /usr/local/bin/yard ghcr.io/marshalyard/signalbox:0.2.0 "$@"
}
yard apply -f resize.yaml
yard get function
```

```yaml
kind: Function
tenant: default
name: resize
runtime: wasm
code: ./resize.wasm            # next to this file, in the folder where you run `yard`
```

- **One place for functions.** If `components.roundhouse.config` has `functions` or `tenants`, roundhouse runs those
  and none of `yard`'s, and `up` says so. To move over, declare them with `yard` and take them out of the file.
- **A variable** that a function names as `${API_KEY}` in tenant `shop` is `TENANT_SHOP__API_KEY` in the `env_file` of
  roundhouse.
- Events still find a function through `pointsman.config` of the file.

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
- **Some things are trainset's to decide:** `server.listen`, `storage.path`, `stationmaster` and `signalbox` of
  roundhouse. Use `port` and `folder` instead. Of `stationmaster`, only `max_age` can be set.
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

## Backups

- **The newest 5 are kept,** or as many as `backup: { keep: … }` says. Files that trainset did not name stay.
- **A backup holds private keys** and is not encrypted. Only root can read it. It is on the same disk, so copy it elsewhere.
- **In it** are `trainset.yaml` and what stationmaster, goodshed, signalbox and pointsman store, with all components' keys.
  Your own key and each `env_file` are not. roundhouse fetches and compiles its functions again.
- **A restore replaces nothing.** To go back, make another backup, `trainset remove --data`, and restore the older one. It
  refuses a backup that newer components wrote.
- **Events can arrive twice:** what was delivered after the backup is delivered again after a restore.

## Build it

```sh
cargo build --release    # Rust 1.95 or newer
```

`tests/end-to-end.sh` installs, uses and removes everything on a fresh machine.

## Tested together

[`set.yaml`](set.yaml) has the versions that belong to this one. Another `version` of a component works too, and gives a
warning.

## Plan

1. `up` and `plan`. Working.
2. An installer that also brings Docker, `status`, `down` and `remove`. Working.
3. Backups, working, and updates.
4. Access from other machines, with TLS.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
