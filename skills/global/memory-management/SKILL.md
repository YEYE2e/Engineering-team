---
name: memory-management
description: Separate global preferences, project knowledge, operational SQLite state, and Graphify structural graphs without duplication.
---

# Memory Management

- **Global memory**: cross-project preferences, standards, and tool policies.
- **Project memory (`.agentos/memory.md`)**: validated architecture decisions, constraints, and stack conventions.
- **Operational state (`state.db`)**: sessions, runs, checkpoints, tasks, and sync backups in SQLite.
- **Structural knowledge (`graphify-out/`)**: codebase relationships via Graphify.
- Never duplicate full engine transcripts into AgentOS memory; store session IDs and concise summaries with provenance and date.
- Never store secrets, tokens, or private business data in versioned memory files.
