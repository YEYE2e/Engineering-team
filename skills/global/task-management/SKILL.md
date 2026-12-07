---
name: task-management
description: Structure tasks with explicit contracts, file ownership, dependency order, and verifiable acceptance criteria.
---

# Task Management

- Every delegated task requires an ID, objective, agent role, dependencies, non-overlapping file ownership, acceptance criteria, forbidden operations, and execution limits.
- Respect the default WIP limit (max 2 concurrent implementation workers).
- Never allow two workers to edit the same files concurrently; use Git worktrees for parallel code changes.
- Verify outputs at phase boundaries before advancing downstream tasks.
