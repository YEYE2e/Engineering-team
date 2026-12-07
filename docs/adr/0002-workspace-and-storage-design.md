# ADR-0002: Workspace and Storage Design

- **Status**: Accepted
- **Date**: 2026-12-07

## Decision

1. **3-Crate Cargo Workspace** for Alpha:
   - `agentos-core`: pure domain logic, config precedence, profiles, tools, skills, agents, routing, tasks, SQLite state, sync/rollback, project init.
   - `agentos-runtime`: async process & RPC adapters (OMP, Command Code, Codex).
   - `agentos-cli`: `agentos` CLI presentation layer.
2. **Storage Separation**:
   - **TOML**: declarative configs, profiles, tool manifests, routing (`config/`, `profiles/`, `tools/`, `.agentos/project.toml`).
   - **Markdown**: human/agent semantic knowledge (`bots/`, `shared/`, `instructions/`, `skills/`, `.agentos/context.md`, `.agentos/memory.md`).
   - **SQLite (`state.db` in WAL mode)**: operational state (`sessions`, `runs`, `checkpoints`, `tasks`, `sync_backups`, `sync_state`) without duplicating full OMP transcripts.
