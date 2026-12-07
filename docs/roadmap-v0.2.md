# AgentOS v0.2 — Architectural Evaluation & Technical Roadmap

## 1. Evidence Driving v0.2 Decisions

From the v0.1.1 5-repetition benchmark (`benchmarks/omp-minimal-eval.ps1 -Runs 5` on Windows 11 x64):

- **`agentos.exe`** is **7.49 MiB** and executes in **15–24 ms** (median).
- **`omp.exe`** is **307.48 MiB**, boots to RPC ready in **510 ms** (minimal) / **678 ms** (standard), consumes **243.4 MiB** peak RSS (minimal) / **278.9 MiB** (standard), and injects **10,408 tokens** (minimal, 10 tools) / **11,285 tokens** (standard, 11 tools) of initial context before the first user turn.
- **`codex.exe`** is **360.33 MiB** and works cleanly via `codex exec --json`.
- **`commandcode`** runs on Node.js via `commandcode.cmd -p --output-format json --max-turns N`.

The heaviest OMP overhead comes from:
1. Bundled Bun runtime + TypeScript codebase + `omp-natives` N-API binary (~307 MiB on disk, ~200+ MiB baseline RSS).
2. Always-loaded built-in tool schemas and system prompt blocks (~10.4K–11.3K initial context tokens).
3. Optional subsystems (LSP, extensions, rules, auto-title) that inflate p95 startup/control latency from **570 ms -> 1,348 ms** and RSS by **+35.5 MiB**.

---

## 2. Evaluation of the 7 Candidate Strategies for v0.2

| # | Option | Utility | Performance | Maintenance Burden | Quality / Risk | Verdict for v0.2 |
|---|---|---|---|---|---|---|
| 1 | **Keep OMP as external RPC runtime (with minimal overlay)** | **High**: Instant multi-provider OAuth, compaction, hashline edits, sessions, gitGuard | Good enough for interactive/agent runs (510 ms ready vs multi-second LLM TTFT) | **Low**: Pinned via `upstream/omp.lock.toml`, zero rebase burden | High reliability, 100% upstream parity | **KEEP (Primary interactive/session runtime)** |
| 2 | **Distribute a custom minimal fork of OMP** | Low-Medium: Could shave ~50-80 MiB off `omp.exe` if voice/collab/predict stripped | Modest (~15-25% disk/RAM reduction; Bun baseline still ~180 MiB RSS) | **High**: Ongoing merge/rebase conflicts with fast-moving upstream Bun+TS+Rust repo | High regression risk on OAuth/providers | **REJECT** (poor ROI vs CLI overlay) |
| 3 | **Build a full native Rust agent loop** | Medium long-term, Low short-term (duplicates provider quirks, OAuth, compaction, tool sandboxing) | **Best** (<20 MiB RSS, <30 ms startup, full prompt token control) | **Very High**: Must track every provider API, OAuth refresh, streaming quirk | High risk of subtle auth/tool regressions | **DEFER (Post-v0.3 / Evaluate only for thin stateless tasks)** |
| 4 | **Reuse native Rust crates from OMP (`omp-edit`, `omp-diff`, `omp-xfs`)** | **High** for local deterministic utilities (hashline edits, fast ignore-aware search, diffs) | Native Rust speed without spawning Bun | **Medium**: MIT-licensed, requires checking workspace coupling in upstream `crates/` | Clean separation if vendored/consumed selectively | **SELECTIVE PILOT in v0.2.x** (only for AgentOS-native local tools, not replacing OMP loop) |
| 5 | **Lightweight adapters for external engines (`commandcode`, `codex`, `omp`)** | **Very High**: Uses existing subscriptions (`Command Code Go`, `ChatGPT Plus`, `Google AI Pro`) natively | Zero extra wrapper overhead beyond Rust CLI (~15 ms) | **Low**: Thin CLI/JSONL contracts already proven in v0.1.1 | Very High — plays to each engine's strengths | **INVEST HEAVILY (Core v0.2 pillar)** |
| 6 | **Build a custom Rust TUI (`ratatui`)** | Medium: Useful for monitoring parallel workers & sessions, NOT required for daily CLI/IDE usage | Fast native rendering | **Medium**: UI layout, terminal compatibility (Windows ConPTY + macOS) | Distracts from core orchestration if built too early | **POSTPONE to v0.2.2+** (optional `agentos-tui` binary only after orchestrator stabilizes) |
| 7 | **Multi-provider deterministic orchestration (worktrees + task DAG + handoffs)** | **Highest**: Unlocks real daily engineering leverage (`Atlas` -> `Builder` on Command Code / `Sentinel` on Codex / `OMP` sessions) | High throughput via max-2 parallel isolated worktrees | **Low-Medium**: Pure Rust in `agentos-core` + existing SQLite `tasks` table | High — enforces WIP=2, disjoint file ownership, human merge gates | **PRIMARY FOCUS of v0.2.0** |

---

## 3. Recommended v0.2 Architecture & Phased Plan

Do **not** rewrite OMP in Rust just for the sake of Rust. Keep **Strategy A + Lightweight Multi-Engine Adapters**, and focus v0.2 on **real daily engineering utility**:

### Phase v0.2.0 — Multi-Engine Orchestration & Worktree Execution
1. **`agentos orchestrate` (Deterministic Task DAG)**:
   - Execute `TaskContract` graphs using `validate_parallel_batch` (WIP <= 2, disjoint `owned_paths`), persisting state in SQLite `tasks` & `checkpoints`.
   - Manage isolated Git worktrees per worker (explicitly documented as workspace isolation, **not** a security sandbox).
   - Route each role deterministically via `resolve_route_detailed`: e.g., `worker` -> `commandcode` (`Command Code Go`), `reviewer` -> `codex` (`ChatGPT Plus`), fallback/deep sessions -> `omp --minimal`.
   - Enforce per-task caps (`--max-turns`, `--timeout`, `paid_overage = false`) and generate structured handoffs (`templates/handoff/handoff.md.tmpl`).
2. **Real Live Verification & macOS CI**:
   - Run GitHub Actions CI matrix on `macos-14` and verify `bootstrap/install.sh` + Unix `0o111` + symlink tests on real Apple Silicon hardware.
   - Add an opt-in, explicitly authorized `agentos verify-worker --live --max-turns 3 --timeout 60` smoke test command.

### Phase v0.2.1 — Token & Context Efficiency (Addressing OMP's 10.4K Initial Token Overhead)
1. **Dynamic Adapter & Workflow Loading**: Load `adapters/*/adapter.toml` and `workflows/*.toml` dynamically instead of static lists.
2. **Selective Native Rust Primitives (OMP Crate Evaluation)**: Evaluate reusing `omp-xfs` / `omp-diff` or native Rust `ignore` + `similar` for AgentOS local context packing (`agentos context --pack`) so workers start with compact, targeted context slices.
3. **Structured Session Telemetry**: Track elapsed wall time, exit codes, and reported token/cost usage (only when reported by engine JSONL — never invented) in SQLite `runs`.

### Phase v0.2.2 — Ergonomics & Optional Observability
1. **`agentos workers list | stop`** and **`agentos sessions inspect <id>`** (displaying runs, checkpoints, recovery mode, and handoffs).
2. **Optional `agentos-tui`** (only if daily multi-worker monitoring proves CLI output insufficient).
