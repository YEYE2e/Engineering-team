# AgentOS v0.1.1 — Scope, Hardening Status & Post-Alpha Roadmap

## Completed in Alpha v0.1.0 & Hardened in v0.1.1
- 3-crate Cargo workspace (`agentos-core`, `agentos-runtime`, `agentos-cli`) compiled with zero `unsafe` blocks and zero clippy warnings.
- 8-layer TOML configuration precedence with per-key provenance, slug validation, and strict security non-relaxation guardrails.
- Declarative tool manifests (`rtk`, `graphify`, `ripgrep`, `agy-fast`, `context7`, `playwright`, `chrome-devtools`), `config/tools.lock.toml` comparison (`agentos update --check`), and timeout-bounded functional verification (`verify_tool`) differentiating `verified`, `installed`, `configured`, `degraded`, and `missing`.
- Transactional sync (`apply_sync`) with pre-flight TOCTOU & symlink checks, SHA-256-verified backups, atomic writes, automatic partial-failure rollback, and post-sync edit protection on `rollback`.
- Centralized Agent Skills (`skills/`) with multiline YAML frontmatter support, merged `agent-optimization` skill (RTK, Graphify, Ripgrep, Context7, agy-fast), and full inventory of `~/.agents/skills` (`docs/audits/skills-inventory.md`).
- Preserved 12-bot roster (`bots/*.md`), 4 shared policies (`shared/*.md`), and Orca compiler (`scripts/build-prompts.ps1`).
- Hardened Tokio async OMP JSONL v1/v2 (`rpc_chunk`) RPC client with bounded inbound/outbound frames, UTF-8 validation, stderr ring buffer, v1 fallback, `set_model`, bounded `mpsc` backpressure, `abort` cancellation, 9-scenario mock suite, and explicit `reopen_completed` vs `recover_interrupted` in `agentos resume`.
- Full worker adapters for Command Code (`-p --output-format json`) and OpenAI Codex (`codex exec --json` + `codex login status`), `--handoff` generation, and deterministic routing (`agentos route`) integrating `routing.toml`, `models.toml`, and `budgets.toml`.
- Reproducible 5-repetition benchmark (`benchmarks/omp-minimal-eval.ps1`) and independent audit report (`docs/audits/v0.1.1-independent-audit.md`).

## Next Milestone (v0.2 Roadmap — see [`docs/roadmap-v0.2.md`](roadmap-v0.2.md))
- `agentos orchestrate` (automated multi-worker Git worktree task DAG enforcing WIP <= 2 and disjoint file ownership).
- Dynamic loading of `adapters/*/adapter.toml` and `workflows/*.toml`.
- Live macOS Apple Silicon CI verification (`macos-14` runner) and selective evaluation of native `omp-diff`/`omp-xfs` crates.
- `agentos workers list|stop`, `agentos sessions inspect`, and optional `agentos-tui` (`ratatui`).

## Known Limitations
- `omp --restore` is interactive-focused; AgentOS `resume` uses OMP RPC `open_session` and distinguishes completed reopening from interrupted recovery via SQLite state.
- `agentos update --check` compares local detected versions against `config/tools.lock.toml` without remote auto-downloads.
- macOS portability is implemented and CI-configured (`bootstrap/install.sh`, `profiles/machines/macos-personal.toml`, Unix `0o111` checks, CI matrix), but **not yet executed on a real macOS host**.
- Live model worker runs remain opt-in / explicitly authorized per run (controlled 7-step worker integration is verified via hermetic fixtures in `cargo test`).
