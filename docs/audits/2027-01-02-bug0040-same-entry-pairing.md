# BUG-0040 — same-entry Qwen4 pairing capture on current main

Date: 2027-01-02. Baseline `main` = `origin/main` = `178b7517ce043e2b0c1fe483ad8e38c4ccd44ce5` at capture time. Worktree `/Volumes/extension/playground/routecodex/bug0040-pairing-20270102` (branch `feat/bug0040-pairing-20270102`). Evidence only: no product change, no production config change, no install, no restart.

## Why this capture exists

`BUG-proj--Users-fanzha-0040` (open): "rcc-10000 的 Qwen4 最小探针响应内容与请求明显不符". The 2027-01-02 window/structure audit could only inspect two retained historical sample pairs (2026-12-11 03:42 and 03:46 PST). Those showed verbatim user text, faithful chat projection, model identity and an unbroken call-id chain, but they are about 19.5 hours away from the reported 2026-12-11 23:13 PST incident. The missing piece was a live, same-entry request/upstream/response triple with a known prompt.

## Method

A recording pass-through proxy was placed in front of the live local Qwen endpoint (port 8100, model `Qwen4-35B-A3B-oQ8e-mtp`), and `rccv4` was started on an isolated loopback port with a single provider pointing at that proxy. Three minimal prompts were sent through the V4 public entry. The recorder wrote exactly what RCC forwarded upstream; the harness wrote exactly what the client received.

Recorder source: `docs/audits/evidence/2027-01-02-bug0040-pairing/recorder.py`.

## Captured triples

| # | Prompt sent by the client | Upstream body RCC sent | Client-visible answer |
| --- | --- | --- | --- |
| 1 | `用一句话回答：1+1等于几？` | `req-1.json`: `model=Qwen4-35B-A3B-oQ8e-mtp`, `messages=1`, `tools=0`, user text verbatim | `resp-1.txt`: `content: "1+1等于2。"` after reasoning deltas |
| 2 | `只回答一个词：紫色犀牛。` | `req-2.json`: same model, `messages=1`, `tools=0`, user text verbatim | `resp-2.txt`: `content: "紫色犀牛。"` |
| 3 | `只回答一个词：绿色灯塔。` | `req-3.json`: same model, `messages=1`, `tools=0`, user text verbatim | `resp-3.txt`: `content: "绿色灯塔"` (JSON body, reasoning tokens 180) |

Checks per request:

1. The upstream request carries exactly one message and the client's user text verbatim — no injected system prompt, no template rewrite, no history replay.
2. `tools` is 0 on the upstream body while the client declared no tools — no silent tool-schema injection.
3. The model name on the upstream body and on the response is the requested `Qwen4-35B-A3B-oQ8e-mtp`.
4. The client-visible answer matches the prompt's instruction in all three cases; nothing unrelated appears in the visible content.

## What this does and does not establish

- Establishes: on current main, the V4 entry forwards the user's text and model unchanged to the Qwen chat upstream, and the answers returned to the client correspond to the prompts. The reported symptom (answer unrelated to input) is not reproduced on this path today.
- Does not establish: the original 2026-12-11 23:13 PST incident's cause. That incident's exact input/upstream/client triple is not among the retained samples, and this run uses a different entry (isolated loopback V4 to the local 8100 endpoint) at a different time. A non-reproduction here is not proof that the historical incident was fixed.
- Item "template rewrite" remains unproven either way: this run shows no rewrite on a minimal no-tools prompt; it does not cover the original 39-tool, 23-input-item request shape.

## Boundaries

Loopback V4 entry against the user's own local Qwen endpoint. No production config file was modified, no install, no supervisor restart, no external provider traffic or credentials. The production `rccv4` supervisor was not touched.
