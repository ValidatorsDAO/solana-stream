# Contributing

Bug reports and pull requests are welcome on
[GitHub](https://github.com/ValidatorsDAO/solana-stream/issues). Report security issues
privately as described in [SECURITY.md](SECURITY.md).

## Checks

CI runs these on every pull request; run them locally before you push:

```bash
cargo test --workspace --locked
cargo test -p solana-stream-sdk --features udp --locked
cargo tree -p solana-stream-sdk --features udp -e normal,build --target all --locked --prefix none \
  | bash scripts/check-udp-deps.sh
bash scripts/tests/check-udp-deps.test.sh
cargo deny check
pnpm install --frozen-lockfile && pnpm audit
node scripts/check-erpc-endpoints.mjs
bash scripts/check-oss-hygiene.sh
bash scripts/check-file-length.sh
bash scripts/sync-starters.sh --check
bash scripts/tests/check-oss-hygiene.test.sh
bash scripts/run-gitleaks.sh git --redact --config .gitleaks.toml --log-opts=--all .
```

For the Python and Go packages and their starters. The tests play `bench/cases` with the server that the first line builds, and skip them without it:

```bash
cargo build -p stream-cases

pip install -e 'package/python[dev]' -r client/geyser-py/requirements.txt -r client/shreds-py/requirements.txt
(cd package/python && ruff check . && ruff format --check . && mypy && python -m pytest)
(cd client/geyser-py && ruff check . && ruff format --check . && python -m pytest)
(cd client/shreds-py && ruff check . && ruff format --check .)
python bench/cases/starter.py python client/geyser-py/main.py
python bench/cases/starter.py --shreds python client/shreds-py/main.py

(cd package/go && gofmt -l . && go vet ./... && go test -race ./...)
(cd client/geyser-go && gofmt -l . && go vet ./... && go test ./... && go build)
(cd client/shreds-go && gofmt -l . && go vet ./... && go build)
python bench/cases/starter.py client/geyser-go/geyser-go
python bench/cases/starter.py --shreds client/shreds-go/shreds-go
```

`scripts/generate-messages.sh` makes the message types of both, from `proto/yellowstone` and from the Shreds proto file of the Rust SDK. When `yellowstone-grpc-proto` moves to a new version, copy its proto files there and run it. `--check` says whether something is out of date.

## Public repository hygiene

This repository is public. `scripts/check-oss-hygiene.sh` (from elsoul/erpc-sdk) blocks:

- `.env` files (the `.env.example` / `.env.sample` templates are allowed, and scanned);
- `*.erpc.global` hosts that are not in `scripts/oss-public-hosts.txt`, the public hosts
  the ERPC dashboard and the slv.dev quickstarts give out. Add a host there and to
  `scripts/check-erpc-endpoints.mjs` together;
- references to other repositories of the `elsoul` organization, internal documents and
  developer home paths;
- credential assignments, bearer tokens, private keys and Solana keypair arrays.

A genuine false positive is fixed in the script, in the same commit, with the reason in
the commit message.

## The `udp` feature's dependencies

`scripts/check-udp-deps.sh` fails when `solana-stream-sdk/udp` builds solana-ledger or the
crates that came with it (Agave's validator crates, RocksDB and bindgen, OpenSSL and native
TLS, bzip2), the unmaintained `instant` from the default Reed–Solomon dependency graph, or `ed25519-dalek` below 2.0.0 / `curve25519-dalek` below 4.1.3, two
vulnerabilities that solana-ledger 4.4 brought into the tests.
Change its lists together with `scripts/tests/check-udp-deps.test.sh`.

## Templates

`slv bot init` copies `temp-release/<template>/` from `main`, and those templates depend
on the published packages. A change to them reaches users as soon as it merges.

Except `trade-app`, their code is a copy of `client/`. Change it there, then run
`bash scripts/sync-starters.sh`. The manifests and READMEs are not copied.
