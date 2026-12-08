# AgentOS v0.1.1 Performance Baseline & OMP Minimal Evaluation

Measured on **Windows 11 (`NT 10.0.26300.0`, AMD64)** using `benchmarks/omp-minimal-eval.ps1 -Runs 5` (2026-12-07) with:
- `agentos` v0.1.1 (release build, `rustc 1.100.1`, `opt-level = 3`, `lto = "thin"`, `strip = true`)
- `omp` v19.4.8 (`~/.bun/bin/omp.exe`)

> **Important Distinctions**:
> 1. **Binary size**: `agentos.exe` (7.49 MiB) is the Rust host CLI only; total installed footprint across external runtimes/tools is ~687.92 MiB.
> 2. **Latency**: RPC ready latency measures process boot + local JSONL readiness, **not** remote LLM time-to-first-token (TTFT).

## 1. Installed Binary Footprint

| Component | Size (bytes) | Size (MiB) | Notes |
|---|---|---|---|
| `agentos.exe` (Rust CLI + SQLite) | 7,855,616 | 7.49 MiB | Standalone native control plane |
| `omp.exe` (Bun + TS + Rust N-API) | 322,419,456 | 307.48 MiB | Upstream execution runtime |
| `codex.exe` (OpenAI Codex CLI) | 377,832,240 | 360.33 MiB | Worker/reviewer harness |
| `rtk.exe` | 9,155,072 | 8.73 MiB | Terminal output filter |
| `rg.exe` | 4,074,496 | 3.89 MiB | Fast regex search |
| **Combined bin sum** | **721,336,880** | **687.92 MiB** | Full local binary footprint |

Initial `instructions/global.md` size: **677 bytes** (cap: 4,096 bytes).

## 2. CLI Startup Latency (n = 5 runs)

| Command | Min | Median | p95 | Max |
|---|---|---|---|---|
| `agentos --version` | 12 ms | **15 ms** | 16 ms | 16 ms |
| `agentos status --json` | 23 ms | **24 ms** | 32 ms | 32 ms |
| `omp --version` | 33 ms | **34 ms** | 35 ms | 35 ms |

## 3. OMP RPC Control-Plane Benchmark: Standard vs Minimal Overlay (n = 5 runs)

| Metric | `omp rpc` (Standard) | `omp rpc` (Minimal Overlay) | Delta |
|---|---|---|---|
| **RPC Ready Latency (median / p95)** | 678 ms / 1,348 ms | **510 ms / 570 ms** | -24.8% med, **-57.7% p95** |
| **RPC Control Task (`get_state`+`models`+`v2`) (med / p95)** | 333 ms / 1,675 ms | **320 ms / 362 ms** | **-78.4% p95** |
| **Idle Memory (RSS median)** | 220.8 MiB | **201.4 MiB** | -19.4 MiB |
| **Active Memory (RSS median)** | 278.6 MiB | **243.3 MiB** | -35.3 MiB |
| **Peak Memory (Peak RSS median)** | 278.9 MiB | **243.4 MiB** | **-35.5 MiB** |
| **CPU Time (median / p95)** | 1,734.4 ms / 1,781.2 ms | **1,437.5 ms / 1,453.1 ms** | -17.1% CPU |
| **Child Processes (max)** | 1 | 1 | — |
| **Loaded Built-in Tools (`dumpTools`)** | 11 | **10** | -1 tool |
| **`get_state` Payload Size** | 52,367 bytes | **48,366 bytes** | -4,001 bytes |
| **Initial Context Overhead (`contextUsage.tokens`)** | 11,285 / 272,000 | **10,408 / 272,000** | **-877 tokens (-7.8%)** |

## 4. Bottleneck Analysis & Future Native Rust Candidates

1. **Primary OMP Cost Drivers**:
   - **Bundled Bun + TypeScript + `omp-natives`**: Accounts for ~307.5 MiB on disk and ~201 MiB baseline idle RSS even with all optional features disabled.
   - **Always-loaded tool definitions & system prompt sections**: Consumes **10,408–11,285 tokens** before the first user turn.
   - **Optional subsystems (LSP, extensions, rules, auto-title)**: Responsible for severe p95 tail latency spikes (1,348 ms -> 570 ms ready; 1,675 ms -> 362 ms control task) and +35.5 MiB RSS.
2. **Reasonable Native Rust Candidates (v0.2+)**:
   - Deterministic local context packing & ignore-aware repo search (`omp-xfs` or Rust `ignore`), structured diffs (`omp-diff`), and multi-worker DAG orchestration (already in `agentos-core`).
   - Do **not** fork OMP or rewrite its full provider/OAuth/compaction loop yet (see [`docs/roadmap-v0.2.md`](roadmap-v0.2.md)).
