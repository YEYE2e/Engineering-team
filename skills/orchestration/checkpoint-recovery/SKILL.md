---
name: checkpoint-recovery
description: Persist session IDs and task checkpoints so interrupted runs can be resumed or inspected cleanly.
---

# Checkpoint & Recovery

- Record runtime session IDs and run states in `state.db` before and after major turns.
- On interruption or timeout, issue an explicit abort/cancel, preserve the session ID, and log the last known state.
- Resume via `agentos resume <session-id>` (using OMP RPC `open_session`) and verify final state before marking complete.
- When budget or permissions are exhausted, save state and stop cleanly.
