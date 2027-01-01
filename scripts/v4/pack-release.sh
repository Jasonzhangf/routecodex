#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
v4_manifest="${repo_root}/v4/Cargo.toml"
runtime_manifest="${repo_root}/v4/skeleton/v4-runtime/Cargo.toml"
release_dir="${repo_root}/v4/artifacts/release"
stage_dir="${release_dir}/stage"

if [[ -z "${CARGO_TARGET_DIR:-}" ]]; then
  if [[ -d "/Volumes/Intel/cargo-target" ]]; then
    CARGO_TARGET_DIR="/Volumes/Intel/cargo-target"
  else
    CARGO_TARGET_DIR="${repo_root}/v4/target"
  fi
fi
export CARGO_TARGET_DIR

# Version source of truth: [package].version in v4/skeleton/v4-runtime/Cargo.toml.
# Fallback: version in root package.json if the runtime manifest has no version line.
version="$(awk '
  /^\[package\]/ { in_pkg=1; next }
  /^\[/ { in_pkg=0 }
  in_pkg && /^version[[:space:]]*=/ {
    gsub(/.*=[[:space:]]*"/, "")
    gsub(/".*/, "")
    print
    exit
  }
' "${runtime_manifest}")"

if [[ -z "${version}" ]]; then
  version="$(node -p "require('${repo_root}/package.json').version")"
fi

if [[ -z "${version}" ]]; then
  echo "pack-release: unable to determine V4 release version" >&2
  exit 1
fi

raw_os="$(uname -s | tr '[:upper:]' '[:lower:]')"
case "${raw_os}" in
  darwin) os="darwin" ;;
  linux) os="linux" ;;
  *) os="${raw_os}" ;;
esac

raw_arch="$(uname -m)"
case "${raw_arch}" in
  arm64|aarch64) arch="arm64" ;;
  x86_64|amd64) arch="x86_64" ;;
  *) arch="${raw_arch}" ;;
esac

archive_name="routecodex-v4-${version}-${os}-${arch}.tar.gz"
archive_path="${release_dir}/${archive_name}"
sha_path="${archive_path}.sha256"

cleanup() {
  rm -rf "${stage_dir}"
}
trap cleanup EXIT

cargo build --release --manifest-path "${v4_manifest}" --bin rccv4

bin_path="${CARGO_TARGET_DIR}/release/rccv4"
if [[ ! -x "${bin_path}" ]]; then
  echo "pack-release: expected executable not found: ${bin_path}" >&2
  exit 1
fi

rm -rf "${stage_dir}"
mkdir -p "${stage_dir}"

cp "${bin_path}" "${stage_dir}/rccv4"
chmod 755 "${stage_dir}/rccv4"
ln -s rccv4 "${stage_dir}/rcc"
ln -s rccv4 "${stage_dir}/routecodex"

tar -C "${stage_dir}" -czf "${archive_path}" rccv4 rcc routecodex

if command -v sha256sum >/dev/null 2>&1; then
  (cd "${release_dir}" && sha256sum "${archive_name}" > "${archive_name}.sha256")
elif command -v shasum >/dev/null 2>&1; then
  (cd "${release_dir}" && shasum -a 256 "${archive_name}" > "${archive_name}.sha256")
else
  echo "pack-release: neither sha256sum nor shasum found" >&2
  exit 1
fi

printf 'version=%s\ntarget_dir=%s\narchive=%s\nsha256=%s\n' \
  "${version}" "${CARGO_TARGET_DIR}" "${archive_path}" "${sha_path}"
