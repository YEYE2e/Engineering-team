# Engineering-team Repository Audit

- **Repository**: `https://github.com/YEYE2e/Engineering-team.git`
- **Audited Branch / Commit**: `agentos_alpha_setup` / `6dece2c`
- **Audit Date**: 2026-12-07

## Existing Assets Preserved

1. **12 Specialized Bots (`bots/*.md`)**:
   - `atlas`, `architect`, `builder`, `sentinel`, `verify`, `medic`, `guardian`, `pixel`, `data`, `turbo`, `forge`, `scribe`.
   - Model-agnostic, responsibility-based, clean separation of mode and output contract.
2. **4 Shared Policies (`shared/*.md`)**:
   - `engineering-standards.md`, `orchestration-policy.md`, `security-policy.md`, `definition-of-done.md`.
   - Enforces WIP limit (max 2 concurrent workers), isolated worktrees, human approval gates, and evidence-based completion.
3. **Project Context Template (`projects/_template/context.md`)**:
   - Standardized overview, stack, verification commands, conventions, and sensitive zones.
4. **Orca Prompt Compiler (`scripts/build-prompts.ps1`)**:
   - Compiles `bots/*.md` + `shared/*.md` into `dist/orca/<bot>/{description.txt, SOUL.md, skills/*/SKILL.md}` (respecting Orca's 200-char description limit) and flat `dist/<bot>.md`.

## Gaps Addressed by AgentOS

- No native Rust CLI or unified diagnostic (`doctor`), sync, backup, or rollback system.
- No declarative TOML configuration precedence, profile dimensions, or tool manifests.
- No SQLite operational state for sessions, runs, checkpoints, or sync state.
- No programmatic OMP RPC client for execution, streaming, cancellation, or session recovery.
