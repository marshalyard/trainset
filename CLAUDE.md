# trainset

Sets up marshalyard on one Linux machine with one command. Its design is at
<https://marshalyard.github.io/docs/design/trainset.html>.

**Before you edit any file, however small the change, invoke the `marshalyard:change-code` skill.**
If you do not have it, follow the rules below.

## Checks

Run these before every commit:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests use `tests/fake/docker`, which stands in for Docker and plays the components. With
`TRAINSET_TEST_GOODSHED=<path>` and the like, the real programs run instead. `tests/end-to-end.sh` uses the real Docker
and first removes it, so run it only on a machine that can be thrown away. CI does.

## Rules

- `main` changes only through a pull request. A person approves every merge.
- Each change also has a pull request in `marshalyard/docs` that adds an entry to
  `src/changes/trainset.md`. The two link to each other; the docs one is merged second.
- `README.md` and `trainset.example.yaml` change in the same pull request as the code they describe.
- The pull request title starts with its kind: `feat:`, `fix:`, `docs:` or `chore:`.
- A change in behaviour comes with a test. A rule that keeps someone out also gets one that tries to
  get around it.
- `set.yaml` names released versions only, which have passed the end-to-end test together.
- Nothing is reachable from other machines unless its owner says so.
- An `up` can be cut off anywhere, and the next one has to finish it. A test does that after each call of `docker`.
- `tests/first-function.sh` has the commands of the page `first-function` in docs. Change both together.
- `install.sh` stays short enough to read before running it. Whatever is hard to do well in a script is in the program.
- Code that another component needs too goes into telegraph, and is not copied.
- Stay in scope: "Not goals" in the design. Ask before adding a dependency.
- No AI attribution lines in commits or pull requests.

## Working

- One task per session. Write decisions into the documents, not only the conversation.
- Search before reading whole files.
