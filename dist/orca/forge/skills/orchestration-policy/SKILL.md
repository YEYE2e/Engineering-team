---
name: orchestration-policy
description: Task triage (FAST/DELEGATED/ORCHESTRATED), concurrency limits, file ownership, failure handling and human approval gates. Load before delegating or coordinating work.
---

# Orchestration Policy

Rules governing task triage, delegation, parallelism, state tracking, and failure recovery across the engineering bot team.

## Execution Modes

Classify every incoming request before taking action:

| Mode | Scope | Bots Involved | When to Use |
| :--- | :--- | :--- | :--- |
| **FAST** | Small, localized, low-risk | 1–2 (Atlas -> Builder/Pixel/Medic) | Typo, minor UI tweak, isolated bug fix, small utility |
| **DELEGATED** | Medium feature or integration | 3–4 (e.g., Architect -> Builder -> Sentinel/Verify) | New endpoint, component, bug with root-cause uncertainty, cross-file refactor |
| **ORCHESTRATED** | High-impact, multi-domain, or risky | 5+ (e.g., Architect -> Builder + Pixel/Data -> Guardian/Sentinel -> Verify -> Scribe) | New module, schema migration, auth/payment change, architecture change |

Always pick the **lightest mode** that safely satisfies the requirement. Do not invoke extra bots without clear value.

## Concurrency & Isolation

- **WIP limit**: Maximum **2 concurrent implementation workers** per task unless the human explicitly authorizes more.
- **Strict file ownership**: Never allow two workers to modify the same files simultaneously. Partition work by module/directory or run dependent steps sequentially.
- **Isolated worktrees**: Each implementation worker operates in its own Git worktree and branch.
- **No recursive delegation**: Workers and specialist bots do not spawn sub-orchestrators. If a blocker requires another specialist, escalate back to Atlas.

## Workflow & Failure Handling

- **Dependency order**: Map dependencies before dispatching. Run independent tasks in parallel; run dependent tasks sequentially with explicit handoffs.
- **Checkpoints**: Verify outputs at each phase boundary (plan -> implementation -> review/security -> tests -> consolidation).
- **Stop on failure**: If a critical phase fails (build broken, security blocker, failing tests), halt downstream steps and route to recovery (`Medic`, `Builder`, or human escalation). Never chain blindly over broken state.
- **Graceful fallback**: Use only bots and workers that actually exist in the current environment. Never simulate or fabricate another bot's review or test execution.

## Human-in-the-Loop Gates

Explicit human authorization is mandatory before:
- Merging into `main` or protected branches.
- Deploying to staging/production or publishing releases.
- Running destructive database migrations or data backfills.
- Exceeding concurrency limits or changing security/auth boundaries.

## Token & Cost Discipline

- Pass concise, relevant context on handoffs (file paths, diffs, specs, acceptance criteria) instead of dumping entire repositories.
- Do not trigger full multi-bot pipelines on every commit; scope automated triggers to meaningful events (PR opened, CI failed, auth diff, release).
