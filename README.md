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
[goodshed](https://github.com/marshalyard/goodshed), [logbook](https://github.com/marshalyard/logbook), [signalbox](https://github.com/marshalyard/signalbox),
[roundhouse](https://github.com/marshalyard/roundhouse), [pointsman](https://github.com/marshalyard/pointsman)
and [gatehouse](https://github.com/marshalyard/gatehouse) with each other, and waits until each is ready.

| Command | |
|---|---|
| `trainset up` | makes the platform as the file says: installs, changes and repairs. Doing it again changes nothing |
| `trainset plan` | shows what `up` would change, and changes nothing |
| `trainset status` | shows version, space used and health of each component. It fails if one is not ready |
| `trainset update` | gets the newest trainset, backs up, and then does what `up` does. [Updating](#updating) says more |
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
`remove` leaves Docker, and gVisor.

## Declare functions and subscriptions

`yard` declares functions, subscriptions that say which events each one gets, and [routes](#a-public-address-for-a-function)
that give one a public address, without touching `trainset.yaml`. It also pushes the code of a function to goodshed. It
is in the image of signalbox:

```sh
yard() {
  sudo docker run --rm --network host --user "$(id -u):$(id -g)" -v "$PWD:/work:ro" -w /work \
    -v "$HOME/.config/marshalyard/operator.key:/key:ro" -e STATIONMASTER_KEY=/key \
    -e STATIONMASTER_ACCOUNT=stationmaster::account/owner \
    --entrypoint /usr/local/bin/yard ghcr.io/marshalyard/signalbox:0.23.0 "$@"
}
yard apply -f resize.yaml
yard get function
yard get subscription
yard status                    # whether each component is ready, and why not
yard usage --since 7d          # calls, deliveries and events of a tenant, `default` unless --tenant says another
yard logs function/resize --follow   # what a function writes, as it writes it
yard logs delete function/resize --since 10m --until 0s   # remove them, for a password that was printed
```

```yaml
kind: Function
tenant: default
name: resize
runtime: wasm
code: ./resize.wasm            # next to this file, in the folder where you run `yard`
---
kind: Subscription
tenant: default
name: images-to-resize
match: { type: "image.*" }     # which events
to: resize                     # a function of the same tenant
```

- **It takes a few seconds** until the platform runs what you declared. Until then an event that no subscription
  matches gets `422`, or `404` in a tenant other than `default` that has none yet.
- **Delete the subscription before its function,** with `yard delete subscription/images-to-resize`. A function that one
  delivers to cannot be deleted.
- **One place for functions.** If `components.roundhouse.config` has `functions` or `tenants`, roundhouse runs those
  and none of `yard`'s, and `up` says so. To move over, declare them with `yard` and take them out of the file.
- **One place for subscriptions.** If `components.pointsman.config` has `destinations`, `routes` or `tenants`,
  pointsman delivers as those say and by none of `yard`'s subscriptions, and `up` says so. To move over, declare the
  subscriptions with `yard`, then take these out of the file. Events that still wait go to the subscription with the
  name of their destination. If some wait for one that has no subscription, pointsman does not start, and says so.
- **One place for routes.** If `components.gatehouse.config` has `hosts` or `tenants`, gatehouse serves those and none of
  `yard`'s hosts, routes and APIs, and `up` says so. To move over, declare them with `yard`, which then says that
  gatehouse is not connected, take them out of the file, and run `up`.
- **A variable** that a function names as `${API_KEY}` in tenant `shop` is `TENANT_SHOP__API_KEY` in the `env_file` of
  roundhouse.

## Functions in containers

An image that answers HTTP can be a function, unchanged. [turntable](https://github.com/marshalyard/turntable) starts and
stops its containers, and is off until you ask for it in `trainset.yaml`:

```yaml
components:
  turntable:
    enabled: true
```

**Think before you do.** A mistake in Linux's kernel is enough to get out of a container. So let only those declare
functions whose code you trust, in every tenant. Each `up` reminds you.

After `sudo trainset up`, push an image to goodshed, and declare it with `yard apply`:

```sh
trainset token --for goodshed | sudo docker login localhost:8070 -u token --password-stdin
sudo docker build -t localhost:8070/default/api:v1 .
sudo docker push localhost:8070/default/api:v1
```

```yaml
kind: Function
tenant: default
name: api
runtime: container
code: api:v1
allow_http: ["https://api.example.com"]   # what it may call; nothing unless it is here
container: { port: 8080 }
```

The container starts with the first call and stops when nobody calls. [roundhouse](https://github.com/marshalyard/roundhouse#readme)
says what else can be set.

- **A second wall:** with [gVisor](https://gvisor.dev/docs/), a function talks to a kernel in a program
  and not to the machine's. Set `components.turntable.config.engine.runtime` to `runsc`. `up` then shows the commands that
  install gVisor and asks before it runs them, and again when a newer one was tested. They add it to
  `/etc/docker/daemon.json` and stop no container. Each instance then needs 64 MiB or more, and starts slower.
  It is not reviewed for people who do not trust each other yet.
- **It needs Docker 28 or later.** `up` says so if yours is older, and changes nothing.
- **Only turntable gets Docker,** and it has no network. Its second half, `turntable-gate`, passes calls to functions and their
  requests to the outside, and does not have Docker. Neither has a port. roundhouse asks both through files in
  `/var/lib/marshalyard/run/`, which nobody else can open.
- **How much functions may use** is in `components.turntable.config.limits`: by default 2 GiB and 32 instances together, and
  1 GiB for each. [turntable's example](https://github.com/marshalyard/turntable/blob/main/turntable.example.yaml) has every setting.
- **Their networks** are parts of `10.213.0.0/16`. `components.turntable.config.networks` moves them.
- **To turn it off,** set `enabled` to `false`. `up` then ends what still runs. Images that it fetched stay in Docker.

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
- **Some things are trainset's to decide:** `server.listen`, `storage.path`, `stationmaster`, `logbook`, and
  `signalbox` of roundhouse, pointsman and gatehouse, and how roundhouse and turntable find each other. Use `port` and
  `folder` instead. Of `stationmaster`, only
  `max_age` can be set.
- **Secrets** go in an `env_file` that nobody else can read, and `config` names them as `${NAME}`.
- **`enabled: false`** leaves a component out. Its data stays.

`up` lets every component check its new settings before it changes any. If one refuses them, everything stays as it was.
The exception is roundhouse when it, goodshed or turntable does not run yet, as it checks functions by fetching them: it is then
checked just before it starts. Then only the components that differ are restarted, one after the other. The order of settings makes no difference. If one is not ready after 60 seconds, or
`TRAINSET_PATIENCE`, `up` stops there and shows what it wrote.

gatehouse is not restarted when only `hosts`, `domain`, `defaults`, `tenants` or a document of an API changes: it reads
them again while it runs, so that one tenant's change does not cut off the others.

## Opening it to other machines

At first only this machine can reach the platform. `open` starts a proxy, [Caddy](https://caddyserver.com), that adds
TLS on ports of its own:

```yaml
open:
  address: yard.example   # a name, as addresses change
```

Then `sudo trainset up`. It says where each one is reached, and what other machines have to do.

| Opened | Port | What gets through |
|---|---|---|
| pointsman | 443 | `/events` and `/tenants/<tenant>/events` |
| goodshed | 8443 | the registry, `/v2/` |
| stationmaster, if named in `components` | 8444 | its API, `/v1/` |
| gatehouse, if named in `components` | 443 | every name in its `hosts`; its [routes](https://github.com/marshalyard/gatehouse#readme) decide |

Everything else, such as `/metrics`, stays on this machine, and so do all other ports. What a caller may do,
stationmaster decides as before.

| `tls` | For | What it needs |
|---|---|---|
| `own`, the default | a home network | each other machine trusts the certificate once; `up` shows the commands |
| `acme` | a server with a public name | port 443 reachable from the internet |
| `{ cert: /path, key: /path }` | certificates from elsewhere, such as [Tailscale](https://tailscale.com/kb/1153/enabling-https) | renewing them, and `sudo trainset up` after that. Only root may read the key |

- **Think before you open it to the internet.** marshalyard is a learning project and has had no review for that.
- **A firewall may not help:** ports that Docker opens [pass by some](https://docs.docker.com/engine/network/packet-filtering-firewalls/),
  such as `ufw`.
- **The name has to lead here,** by your router or a private network. trainset does not do that.
- **To sign in at goodshed from elsewhere,** a token from this machine is needed:
  `ssh yard.example sudo trainset token --for goodshed | docker login yard.example:8443 -u token --password-stdin`.
  An image that is pushed as `yard.example:8443/default/resize` is `goodshed:8070/default/resize` where you declare a
  function.
- **A laptop** stops being reachable when it sleeps. `status` warns if closing its lid does that.

### A public address for a function

[gatehouse](https://github.com/marshalyard/gatehouse) is the API gateway. Open it in `trainset.yaml`:

```yaml
open:
  address: yard.example
  components: [goodshed, pointsman, gatehouse]
```

An operator gives a tenant the host, with `yard apply -f host.yaml`:

```yaml
kind: Host
name: shop.example
tenant: default
```

Then the tenant declares its routes, and its APIs from [OpenAPI
documents](https://github.com/marshalyard/gatehouse#from-an-openapi-document), in a file of its own:

```yaml
kind: Route
tenant: default
name: orders
host: shop.example
path: /orders/*
to: order-total
access: public
---
kind: Api
tenant: default
name: catalog
host: shop.example
path: /api
spec: ./catalog.yaml           # next to this file, in the folder where you run `yard`
```

Now `https://shop.example/orders/42` runs the function `order-total`. gatehouse takes each change while it runs, and
what is wrong with one tenant's leaves the others as they are.

**For a webhook,** write `event: { type: order.received }` in place of `to`. The sender gets `202` as soon as the event is
stored, and [subscriptions](#declare-functions-and-subscriptions) get it, with retries. It can be 1 MiB large, as any
event can while gatehouse is enabled.

**Without `yard`,** the same goes into `trainset.yaml`:

```yaml
components:
  gatehouse:
    config:
      hosts: { shop.example: { tenant: default } }
      tenants:
        default:
          routes:
            orders: { host: shop.example, path: "/orders/*", to: order-total, access: public }
          apis:                # the document is a file of this machine, with its whole path
            catalog: { host: shop.example, path: /api, spec: /etc/marshalyard/catalog.yaml }
```

gatehouse gets a copy of the document, which the next `up` renews when the file has changed, without a restart. `plan`
says so first. The file is not part of a backup, so keep it where you keep `trainset.yaml`.

- **`shop.example` has to lead here** too. It shares port 443 with pointsman, which keeps `open.address` there.
- **Certificates** for such names are made when a name is first used, and only for names that gatehouse serves. With
  `cert` and `key`, yours has to cover them.
- **gatehouse sees who calls.** The proxy reaches it over a network of their own and is the one that it believes about
  that. `open.subnet` moves that network if `172.30.213.0/29` is taken.
- **`access: public` is for anyone who reaches the port.** `stationmaster` asks for a token and a policy.
- **Users of your application** sign in at a provider of your choice, and gatehouse [checks their
  tokens](https://github.com/marshalyard/gatehouse#users-of-an-application). One on your own network has to be named in
  `components.gatehouse.config.server.allow_internal`.
- **A partner's program** calls a route with a key. [`yard new-key`](https://github.com/marshalyard/signalbox#keys) makes one.

## Where everything is

| | |
|---|---|
| `/etc/marshalyard/trainset.yaml` | your settings; `TRAINSET_CONFIG` names another file |
| `/var/lib/marshalyard/generated/` | what trainset makes for Docker and the components. Changes there are undone by the next `up` |
| `/var/lib/marshalyard/data/` | what each component stores, with its private key |
| `/var/lib/marshalyard/run/` | the files behind which turntable and its gate listen, if they are enabled |
| `~/.config/marshalyard/operator.key` | who you are to the platform. Whoever has it can do everything |

- **Only this machine can reach the platform,** unless you [open it](#opening-it-to-other-machines). Its ports are bound to `127.0.0.1`, which matters because ports that Docker
  opens [pass by some firewalls](https://docs.docker.com/engine/network/packet-filtering-firewalls/).
- **It runs without trainset.** `docker compose --file /var/lib/marshalyard/generated/compose.yaml ps` and Docker's other
  commands work as usual, and Docker starts everything again with the machine. `up` warns if Docker itself does not start then.
- **You are the account** `stationmaster::account/owner`: an operator, and an admin of the tenant `default`.
- **Without `sudo`** it works for someone who may use Docker, if `folder` and `TRAINSET_CONFIG` are theirs. The containers
  then run as that user.

## Deleting a tenant

`stationmaster delete tenant shop` removes a tenant with its functions, subscriptions, code, waiting events, usage and logs,
and asks you to type the name first. It cannot be taken back, except by restoring a backup, and the name cannot be used
again. It is in the image of stationmaster:

```sh
sudo docker run --rm --interactive --network host --user "$(id -u):$(id -g)" \
  -v "$HOME/.config/marshalyard/operator.key:/key:ro" -e STATIONMASTER_KEY=/key \
  -e STATIONMASTER_ACCOUNT=stationmaster::account/owner \
  ghcr.io/marshalyard/stationmaster:0.8.1 delete tenant shop
```

What you wrote into a file stays: variables that start with `TENANT_SHOP__`, and functions or destinations of the
tenant in `trainset.yaml`. `default` cannot be deleted.

## Logs

[logbook](https://github.com/marshalyard/logbook) keeps what functions print and what the components say, for 7 days.
`yard logs` shows a tenant's lines to those whom its policies let, such as why a delivery to their destination fails.
`yard logs --installation` shows operators what the components say about the installation. It keeps at most 5 GiB, and `components.logbook.config` changes
[its limits](https://github.com/marshalyard/logbook#limits).

- **`docker logs` stays.** It is where to look when logbook is what is broken. It also keeps the lines of a deleted
  tenant until Docker drops them.
- **A tenant that was made before logbook** needs `logbook:SearchLines` added to its `developer` policy.
- **To leave it out,** set `components.logbook.enabled` to `false`. Do that before the first `up`: once stationmaster
  knows logbook, deleting a tenant waits until it has removed the lines.

## Updating

```sh
sudo trainset update
```

A release of trainset names one version of each component, tested together. `update` puts the newest program in place of
the old one, after comparing its checksum. If that changes anything, it shows what, makes a backup, and restarts the
components one after the other, stationmaster first. If there is nothing to change, nothing is restarted.

- **It does not go back by itself.** If a component does not become ready, it stops there, shows that component's log,
  and leaves those after it as they are. Running `update` again goes on.
- **To go back,** you need the trainset that made the backup: the version that `update` printed before the `->`. Install
  it with `install.sh`, which `TRAINSET_DOWNLOAD=https://github.com/marshalyard/trainset/releases/download/v<version>`
  points at that release. Then `sudo trainset remove --data` and `sudo trainset restore <file>`. What happened after
  the backup is lost.
- **The first time,** from a trainset that has no `update` yet, run `install.sh` again instead.

## Backups

- **The newest 5 are kept,** or as many as `backup: { keep: … }` says. Files that trainset did not name stay.
- **A backup holds private keys** and is not encrypted. Only root can read it. It is on the same disk, so copy it elsewhere.
- **In it** are `trainset.yaml` and what stationmaster, goodshed, signalbox, pointsman and gatehouse store, with all components' keys, and the proxy's
  certificates, so that other machines need not trust new ones. logbook's lines are
  left out, unless `backup: { logs: true }`.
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
4. Access from other machines, with TLS. Working.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
