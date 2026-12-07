# AgentOS Architecture

AgentOS separates responsibilities into clean layers with inward-pointing dependencies:

1. **Presentation Layer (`crates/agentos-cli`)**: `clap` CLI, human and `--json` output, deterministic exit codes.
2. **Application Layer (`crates/agentos-cli/src/commands`)**: `install`, `doctor`, `status`, `sync`, `rollback`, `update --check`, `tools`, `skills`, `agents`, `profiles`, `use`, `providers`, `models`, `init`, `context`, `run`, `sessions`, `resume`.
3. **Configuration Layer (`agentos-core::config`, `profiles`)**: 8-layer precedence with per-key provenance and strict security non-relaxation.
4. **Runtime Integration (`agentos-runtime`)**: Async OMP JSONL v1/v2 RPC client, Command Code headless adapter, Codex discovery adapter.
5. **Orchestration Layer (`agentos-core::routing`, `tasks`, `skills/orchestration`)**: Deterministic role-to-tier routing, task contracts, WIP limits, disjoint file ownership.
6. **Knowledge Layer (`bots/`, `shared/`, `instructions/`, `skills/`, `templates/`)**: Single source of truth for agents, policies, and progressive-disclosure skills.
7. **State Layer (`agentos-core::state`)**: SQLite (`state.db`) for sessions, runs, checkpoints, tasks, and sync backups/hashes.
8. **Tool Integration Layer (`agentos-core::tools`, `tools/`)**: Declarative manifests and cross-platform live detection.
