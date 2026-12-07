# AgentOS Security & Privacy (v0.1.1)

- **Zero Credentials in Git**: No API keys, OAuth tokens, emails, or org IDs are stored in versioned files or SQLite summaries. AgentOS never extracts private credentials or implements unauthorized authentication flows.
- **Secret & PII Redaction**: `agentos-core::redact::redact_secrets` strips PEM private keys, `Bearer`/`Basic` tokens, JWTs (`eyJ...`), `sk-`, `AIza`, `gh*_/github_pat_`, `xox*-`, JSON/key-value secret fields, and email addresses before persisting prompts, errors, checkpoints, or handoffs.
- **Path & Symlink Safety**:
  - `safe_join` rejects `..` traversal, absolute/prefix overrides, intermediate symlink components (even for non-existent target files), and ancestor symlink escapes.
  - `ensure_not_symlink` rejects symlink targets (including dangling symlinks) prior to sync reads/writes/rollbacks.
  - `validate_slug` restricts profile identifiers (`[A-Za-z0-9_][A-Za-z0-9_-]{0,63}`) before path construction.
  - `skills.rs` skips symlinked directories and bounds directory walk depth.
- **Transactional Sync & Backup Integrity**:
  - `apply_sync` re-verifies source/target hashes pre-flight, stages SHA-256-verified backups before mutating disk, uses PID+sequence unique atomic temp files, and automatically rolls back partial failures.
  - `rollback_sync` verifies backup existence and SHA-256 integrity before mutating disk, refuses to silently delete newly created files edited post-sync unless `--force` is specified, and never deletes files outside the reverted transaction.
- **Process & Protocol Safety**:
  - All external tools (`omp`, `commandcode`, `codex`, `rtk`, `rg`, `graphify`, `playwright-cli`) are invoked via structured `Command::args` with explicit timeouts and `kill_on_drop(true)` without shell interpolation.
  - OMP RPC client enforces `maxFrameBytes` on both outbound and inbound lines, validates UTF-8 explicitly, and caps captured `stderr` at 8 KiB.
- **Security Precedence**: Lower-trust layers (machine/domain/execution profiles and `.agentos/project.toml`) cannot relax `auto_merge = false`, `auto_deploy = false`, or `paid_overage = false`.
- **Isolation Boundary Warning**: A **Git worktree is workspace isolation only — it is NOT a security sandbox**. Untrusted repositories, docs, or prompt-injection payloads still execute with the host user's filesystem/network privileges unless wrapped in an OS sandbox (e.g., Codex `-s workspace-write` or container/VM). Never run external tests against confidential enterprise data without explicit authorization.
