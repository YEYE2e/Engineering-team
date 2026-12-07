# AgentOS — Repository Instructions

AgentOS is a Rust-first AI development infrastructure built on `Engineering-team`, preserving the 12-bot roster (`bots/*.md`), shared policies (`shared/*.md`), and Orca prompt compiler (`scripts/build-prompts.ps1`).

## Build & Verify
```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --locked
```

## Architecture
- `crates/agentos-core`: config precedence, profiles, tools, skills, agents, routing, tasks, SQLite state, sync/rollback, project init.
- `crates/agentos-runtime`: OMP JSONL v1/v2 RPC client, Command Code & Codex adapters.
- `crates/agentos-cli`: `agentos` CLI binary.

## Guardrails
- Never commit secrets, tokens, emails, or `.agentos/local/`.
- Never add excluded tools (`opencode`, `claude-mem`, `codegraph`, `headroom`, or Claude Code integrations).
- Never relax `security.auto_merge`, `security.auto_deploy`, or `security.paid_overage` in project/profile configs.
- Preserve `bots/*.md`, `shared/*.md`, `projects/_template/context.md`, and `scripts/build-prompts.ps1`.
