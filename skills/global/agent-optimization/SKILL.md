---
name: agent-optimization
description: Optimize terminal commands, repository exploration, context usage, and token consumption without compromising correctness.
---

# Agent Optimization

## Terminal (RTK)
- Prefer `rtk` for supported commands (`rtk git status`, `rtk git diff`, `rtk git log -5`, `rtk cargo test`, `rtk npm test`).
- Use native commands when `rtk` does not support an operation.
- Preserve unfiltered native output when full diagnostics or exact failure details are required.

## Repository Exploration (Graphify, Ripgrep & agy-fast)
- Prefer existing `graphify-out/` graphs when relevant to understand architecture and dependencies; always verify graph findings against source files and never rebuild graphs unnecessarily.
- Use `rg` (ripgrep) or `agy-fast` (`batch_search`, `quick_outline`, `read_slices`) for targeted searches before reading files.
- Avoid unnecessary full repository scans; read only relevant line ranges and avoid repeated searches or file reads.

## Documentation & MCP Hygiene (Context7 & agy-fast)
- Use `Context7` on demand for up-to-date framework/library API references instead of guessing or pulling full web pages.
- Batch independent searches, edits, and checks with `agy-fast` when available; avoid redundant MCP calls and repeated reads of unchanged files.

## Context & Verification
- Load specialized skills progressively on demand rather than preloading all references.
- Never sacrifice correctness, security, or verification for token savings.
- Report exact commands run, observed outcomes, and actual tool errors.
