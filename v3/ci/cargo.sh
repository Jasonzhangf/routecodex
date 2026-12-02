#!/usr/bin/env sh
set -eu

ROUTECODEX_GATE_ROOT="$(git rev-parse --show-toplevel)"
export ROUTECODEX_GATE_ROOT
cd "$ROUTECODEX_GATE_ROOT/v3"
subcommand="$1"
shift
exec cargo "$subcommand" --manifest-path ci/Cargo.toml "$@"
