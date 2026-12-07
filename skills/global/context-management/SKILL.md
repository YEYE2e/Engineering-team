---
name: context-management
description: Enforce progressive disclosure, compact global instructions, and minimal handoff context across sessions and agents.
---

# Context Management

- Keep global instruction files compact (<= 4096 bytes).
- Load project context (`AGENTS.md`, `.agentos/context.md`), domain skills, and tool references only when needed for the active task.
- Pass scoped handoffs (goal, target file paths, acceptance criteria, constraints) instead of dumping full conversation transcripts.
- Trigger compaction or fresh session handoffs when context grows stale or noisy.
