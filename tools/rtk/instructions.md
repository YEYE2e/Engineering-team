# RTK Usage Guidelines

- Prefer `rtk git status`, `rtk git diff`, `rtk cargo test`, `rtk npm test` for noisy command outputs.
- Fall back to native unfiltered output when full diagnostics or exact exit codes are required.
- Never use RTK to hide errors during security or correctness audits.
