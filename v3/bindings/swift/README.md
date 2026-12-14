# AppSDK Table Engine v1 for macOS

Build from a clean RouteCodex checkout with Xcode command line tools and rustup.
Run inside `v3/bindings/swift` to select `v3/rust-toolchain.toml`.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./verify.sh
(cd target/AppSDK && shasum -a 256 -c SHA256SUMS)
```

`verify.sh` builds and links both macOS 13+ architectures and executes the host
slice. On Apple Silicon with Rosetta run `./verify.sh arm64 x86_64` to execute
both. Intel execution under Rosetta does not establish native Intel coverage.
See `Consumer.swift` for the controlled consumer and `verify.sh` for exact
Swift module and link commands.

Distribute `target/AppSDK` as a unit. Verify the manifest against a trusted
build before use. `build.txt` records the binding revision, local changes,
source hashes and tool versions. The bundled Cargo.lock is the `v3/Cargo.lock`
workspace lock, which is the only lock cargo reads for this build and records
the core Git source plus transitive checksums. This crate has no separate lock
file. The standalone Cargo.toml pins the shared
[core](https://github.com/Jasonzhangf/routecodex/tree/ae45194cbfd7a55b6878e9078e9730a4e0630902/v3/crates/routecodex-v3-fsm)
for tests, CI and release with `--locked`. Only the shared maintainer updates it.

In Xcode compile `TableEngine.swift` in a Swift target named `AppSDKTableEngine`,
add the bundle's `include` directory to Swift Import Paths for that target and
its consumers, and link the target and universal `libappsdk_swift.a` once in
the final executable. No Rust runtime installation is needed on the client.

```swift
import AppSDKTableEngine
let request = #"{"facts":{"ready":true},"rules":[{"when":{"ready":true},"plan":"run"}]}"#
let plan = try TableEngine.decideJSON(request)
print(plan) // "run" as JSON
```

Pass complete [v1 requests](../../crates/routecodex-v3-fsm/README.md#json-interface).
The synchronous, reentrant call forwards UTF-8 to Rust `decide_json` → `decide`.
Swift returns the serialized plan unchanged. Apply effects only after success.
`Failure.rejected` carries the exact engine code, including guard denial in
`all` mode. `Failure.bridge` reports buffer, encoding or caught panic failures.
Process aborts such as allocator exhaustion are outside this contract.

The versioned C interface in `include/AppSDK.h` borrows immutable bytes for
one call. `size_t` lengths count bytes including embedded zeros and exclude any
terminator. Rust owns each independent result. Read `int32_t status` and copy
`len` bytes before calling `appsdk_v1_release` once on the unchanged struct,
including errors. Never use `free` or race a read with release. Swift copies
into a String and releases with `defer`. Calls share no mutable decision state.

This package establishes functional compatibility. No comparable previous
Swift baseline exists. No performance qualification or hot-path migration is claimed.
