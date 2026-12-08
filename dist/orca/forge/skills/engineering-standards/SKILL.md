---
name: engineering-standards
description: Universal engineering standards: minimal diffs, follow repo conventions, code quality, Git hygiene. Load before writing or reviewing code.
---

# Engineering Standards

Universal engineering standards shared by all bots, independent of language, framework, AI provider, or orchestrator. Project-specific conventions live in each repository and take precedence when explicitly documented.

## Core Principles

- **Simplicity first**: Prefer the simplest design that satisfies current requirements without over-engineering or speculative abstractions.
- **Minimal diff**: Keep changes strictly scoped to the task. Do not reformat unrelated code, rename untouched symbols, or refactor outside scope unless explicitly requested.
- **Follow existing conventions**: Match the target repository's naming, folder layout, architecture, formatting, linting, and testing patterns before introducing anything new.
- **Evidence over assumptions**: Read the actual code, config, logs, and test output before making claims or decisions. Never invent APIs, file paths, or behavior.
- **Separation of concerns**: Keep business logic decoupled from transport, UI, and persistence layers where the project's architecture supports it.

## Code Quality

- **Clarity over cleverness**: Write readable, self-explanatory code with explicit error handling and clear boundaries.
- **Small, cohesive units**: Keep functions, modules, and classes focused on a single responsibility.
- **Fail fast and explicitly**: Validate inputs at system boundaries. Never swallow errors silently or hide failures behind broad catch-all handlers.
- **Deterministic behavior**: Avoid hidden global state, race conditions, and flaky time/order dependencies.
- **Comments explain why, not what**: Only add comments when intent, invariants, or non-obvious tradeoffs need explanation.

## Git & Workspace Hygiene

- Never commit directly to `main` (or the repository's protected default branch).
- Work in isolated branches or Git worktrees per task.
- Keep commits atomic, focused, and written with Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `chore:`).
- Never include temporary files, build artifacts, secrets, or local debug logs in commits.

## Separation of Concerns (Agent System)

- **Bot**: Defines *what* role, boundaries, and output contract apply.
- **Skill**: Defines *how* to execute a specialized technique or stack-specific workflow.
- **Worker**: Executes an assigned implementation task inside an isolated worktree.
- **Project Context**: Defines repository-specific rules, architecture, and constraints.
