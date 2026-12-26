# Responses terminal projection — local recheck

Parent: `34bc85b8962aab088efeaeadd63b5430a7612a82`.

- Before the fix, the runtime and server `--lib bug0054` regression run exited 101. The explicit event sharing the local empty-response code lacked an attempt source. The typed relay event did not project. The statusless non-event and HTTP 429 controls passed before the latter assertion.
- After the fix, both regressions passed (exit 0). The original 200 witness remains intact; HTTP and WS consume the same client projection. The WS check exercises frame construction, not a socket handshake.
- `cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-server --test bug0053_responses_sse_terminal_after_keepalive --test server_contracts bug005 -- --nocapture --test-threads=1` exited 0. The committed stream ends with one error after keepalive and clean EOF. The gateway returns 502 JSON. Each fixture checks a single failed ledger entry against the started request key and preserves the rate-limit classification. Fixture homes were removed. Gateway console classification still shows `network_error`.
- `cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-runtime --lib responses_relay_runtime -- --test-threads=1` exited 0 (204 passed).
