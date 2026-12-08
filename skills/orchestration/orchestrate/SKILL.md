---
name: orchestrate
description: Harness-independent 12-step orchestration workflow selecting FAST, DELEGATED, or ORCHESTRATED execution with deterministic routing and verification.
---

# Universal Orchestration

Select the lightest mode that safely satisfies the task:
- **FAST (1-2 agents)**: localized fix, small utility, minor UI tweak.
- **DELEGATED (3-4 agents)**: medium feature, integration, cross-file refactor.
- **ORCHESTRATED (5+ agents)**: multi-domain module, schema migration, auth/security change.

## 12-Step Flow

1. **Bootstrap**: Load `.agentos/project.toml`, `AGENTS.md`, and active machine/domain/execution profiles.
2. **Discover**: Check available tools (`agentos doctor`), skills, and existing `graphify-out/` graphs.
3. **Understand**: Read relevant specs, code, and constraints; clarify only blocking ambiguities.
4. **Select profile**: Confirm execution profile (`economy`, `balanced`, `quality`, `endurance`) and budget limits.
5. **Plan**: Define ordered steps, acceptance criteria, and human-in-the-loop gates.
6. **Decompose**: Split into non-overlapping tasks with explicit file ownership (max 2 concurrent workers).
7. **Route**: Map each role (`planner`, `worker`, `reviewer`, `explorer`) to an authorized harness/tier via `config/routing.toml`.
8. **Execute**: Run tasks sequentially or in isolated Git worktrees via real runtime execution (never simulate delegation).
9. **Verify**: Execute build, lint, tests, and independent review (`Sentinel` / `Verify` / `Guardian` as triggered).
10. **Repair**: On failure, halt downstream work and route with exact logs to `Medic` or `Builder`.
11. **Persist**: Save session IDs, checkpoints, and concise memory updates with provenance.
12. **Continue or finish**: Resume interrupted checkpoints if needed, or report verified results and Git state.
