#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export MACOSX_DEPLOYMENT_TARGET=13.0
export CARGO_TARGET_DIR="$PWD/target"
out=target/AppSDK
mkdir -p "$out/include"
cargo test --locked
cargo build --release --locked --target aarch64-apple-darwin --target x86_64-apple-darwin
cp include/{AppSDK.h,module.modulemap} "$out/include/"
# The v3 workspace lock decides this build; a nested lock here is not read by cargo.
cp TableEngine.swift ../../Cargo.lock "$out/"
lipo -create target/{aarch64,x86_64}-apple-darwin/release/libappsdk_swift.a -output "$out/libappsdk_swift.a"
lipo -info "$out/libappsdk_swift.a"
{
    git rev-parse HEAD
    git status --short -- .
    rustc -Vv
    swiftc --version
    xcrun --show-sdk-version
    shasum -a 256 Cargo.toml src/lib.rs verify.sh
} > "$out/build.txt"
(cd "$out" && shasum -a 256 build.txt Cargo.lock TableEngine.swift include/{AppSDK.h,module.modulemap} libappsdk_swift.a > SHA256SUMS && shasum -a 256 -c SHA256SUMS)
for cpu in arm64 x86_64; do
    dir=target/$cpu
    mkdir -p "$dir"
    flags=(-O -target "$cpu-apple-macosx13.0" -I "$out/include")
    swiftc "${flags[@]}" -emit-library -static -emit-module -module-name AppSDKTableEngine \
        -emit-module-path "$dir/AppSDKTableEngine.swiftmodule" "$out/TableEngine.swift" -o "$dir/libAppSDKTableEngine.a"
    swiftc "${flags[@]}" -I "$dir" Consumer.swift "$dir/libAppSDKTableEngine.a" "$out/libappsdk_swift.a" -o "$dir/consumer"
    file "$dir/consumer"
done
for cpu in "${@:-$(uname -m)}"; do
    echo "Running $cpu"
    arch -"$cpu" "target/$cpu/consumer"
done
