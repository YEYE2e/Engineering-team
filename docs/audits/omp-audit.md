# Oh My Pi (OMP) Technical Audit

- **Upstream Repository**: `https://github.com/can1357/oh-my-pi.git`
- **Reference Tag / Commit**: `v19.4.8` / `72d16a4da381d0a95df762298decd38a9cb060c1`
- **License**: MIT (`Copyright (c) 2025 Mario Zechner`, `2025-2026 Can Bölük`, `2026 Stencil Labs, Inc.`)
- **Audit Date**: 2026-12-07

## Architectural Findings

OMP is a **hybrid Bun (>=1.4.4) + TypeScript + Rust N-API** monorepo:
- **TypeScript/Bun**: Agent loop (`packages/agent`), provider streaming & auth (`packages/ai`), CLI/RPC/ACP/sessions/skills/compaction/MCP (`packages/coding-agent`), catalog (`packages/catalog`), TUI (`packages/tui`), memory (`packages/mnemopi`), compaction (`packages/snapcompact`), wire schema (`packages/wire`).
- **Rust N-API (`crates/*`)**: `omp-natives` cdylib exposing `omp-ast`, `omp-builtins`, `omp-diff`, `omp-edit` (hashline), `omp-iso`, `omp-predict`, `omp-shell` (embedded bash 5.3), `omp-vcs` (gitoxide/jj), `omp-vfs`, `omp-voice`, `omp-web`, `omp-xfs` (fast walker/grep).
- **Standalone Rust RPC SDK**: `sdk/rust/omp-rpc` (MIT, `publish = false`) implements the custom JSONL v1/v2 (`rpc_chunk`) protocol over stdio.
- **Local Binary**: `omp.exe` v19.4.8 is `322,419,456` bytes (~307.5 MiB) on Windows.

## Component Decision Matrix

| Componente | Responsabilidad | Dependencias | Reutilizar | Desactivar | Portar | Posponer |
|---|---|---|---|---|---|---|
| `packages/coding-agent` (RPC/Session/Loop) | Core agent loop, JSONL RPC v1/v2, sessions, compaction, MCP | Bun, `packages/ai`, `packages/agent`, `omp-natives` | Yes (via RPC) | No | No (post-Alpha) | Yes (full loop) |
| `packages/ai` | Multi-provider streaming, OAuth/auth, model compat | Bun | Yes (via OMP) | Unused providers | No | Yes |
| `sdk/rust/omp-rpc` | Typed Rust client for `omp --mode rpc` | `serde`, `serde_json` | Reference contract | N/A | Clean-room subset | N/A |
| `crates/edit` & `crates/diff` | Hashline edit matching & structured diff | `omp-diff` | Yes (inside OMP) | No | Candidate later | Yes |
| `crates/xfs` & `crates/vcs` | Async ignore-aware search & gitoxide/jj | `ignore`, `gix`, `jj-lib` | Yes (inside OMP) | No | Candidate later | Yes |
| `crates/iso` | APFS/btrfs/ProjFS/worktree isolation | OS primitives | Yes (worktrees) | No | No | Yes |
| `packages/coding-agent` LSP & DAP | Language server diagnostics & debugger | External LSPs | Optional | Yes (in minimal) | No | Yes |
| `crates/voice` & Live Voice RPC | Microphone, Opus, WebRTC TTS | `opus`, `webrtc`, `ptts` | No | Yes (in minimal) | No | No |
| `crates/predict` | SmolLM2 / ngram word completion daemon | `candle-core`, `tokenizers` | No | Yes (in minimal) | No | No |
| `packages/collab-web` & `packages/browser-relay` | Remote web collab & Chrome relay | React, Puppeteer | No | Yes (in minimal) | No | No |
| `packages/tui` & `packages/mnemopi` | Full terminal UI & long-term memory DB | Bun, N-API | No (CLI-first) | Yes (`--no-ui`) | Minimal TUI later | Yes |
