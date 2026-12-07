---
name: model-routing
description: Route agent roles to fast, standard, or advanced tiers across authorized harnesses without assuming unverified model access.
---

# Model Routing

- Separate **role**, **harness**, **provider**, **model**, **reasoning level**, and **budget**.
- Use deterministic rules in `config/routing.toml` rather than extra LLM calls for routing.
- Distinguish `advertised`, `discovered`, `authorized`, and `verified` model states.
- Fall back only across authorized providers; never enable paid overage automatically.
- Report quota/usage as unknown when unavailable instead of inventing percentages.
