# ADR-0001: OMP Integration Strategy

- **Status**: Accepted
- **Date**: 2026-12-07

## Context

AgentOS needs a reliable, multi-provider agent execution engine immediately for Alpha v0.1.0 without rewriting an entire LLM streaming, tool-calling, compaction, and OAuth stack from scratch. We evaluated three strategies against `oh-my-pi` v19.4.8 (`72d16a4da381d0a95df762298decd38a9cb060c1`).

## Options Considered

| Criterion | Strategy A: Rust Host + OMP RPC + Minimal Overlay | Strategy B: Custom OMP Minimal Fork | Strategy C: Native Rust Harness |
|---|---|---|---|
| Performance / Startup | Native Rust CLI (<10ms); OMP spawned only for runs | Same OMP binary unless modules stripped from bundle | Fastest overall, no Bun runtime |
| Memory / Size | Small `agentos` binary (~4-8 MiB) + upstream `omp.exe` | Slightly smaller bundle if collab/voice stripped | Minimal footprint |
| Complexity & Maintenance | Low: tracks upstream `omp` releases via `omp.lock.toml` | High: rebasing fork against active upstream | Very High: reimplements providers, OAuth, compaction |
| Compatibility & Auth | 100% compatible with existing OMP OAuth & sessions | Risk of breaking internal imports/builds | Must reimplement every provider & OAuth flow |
| Regression Risk | Low | Medium-High | High |
| Development Time | Fast (ideal for Alpha) | Slow | Months |

## Decision

Adopt **Strategy A (Rust Host over OMP JSONL RPC v1/v2)** combined with an AgentOS-managed **OMP Minimal configuration overlay** (`adapters/omp/minimal-config.yml` + `--no-ui --no-lsp --no-extensions --no-rules --no-title`).

- Implement a focused, Tokio-async clean-room RPC client in `crates/agentos-runtime` supporting protocol v2 `rpc_chunk` reassembly, streaming events, cancellation (`abort`), and session recovery (`open_session`).
- Defer maintaining an OMP fork (Strategy B) unless benchmarks in `benchmarks/omp-minimal-eval.ps1` demonstrate material gains not achievable via CLI flags and config overlays.
- Reserve Strategy C for small, high-value Rust primitives in future milestones.
