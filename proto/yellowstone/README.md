# Yellowstone gRPC protocol

`geyser.proto` and `solana-storage.proto` are unchanged copies from the crate
[`yellowstone-grpc-proto`](https://crates.io/crates/yellowstone-grpc-proto/14.0.1) 14.0.1
([rpcpool/yellowstone-grpc](https://github.com/rpcpool/yellowstone-grpc), Apache-2.0), the
version that the Rust SDK uses. The Python and Go packages are generated from them:

```bash
bash scripts/generate-messages.sh           # writes the files
bash scripts/generate-messages.sh --check   # fails when they are not what is in git
```

To move to a new version, copy the two files of the version in `Cargo.lock` here, and run it.
