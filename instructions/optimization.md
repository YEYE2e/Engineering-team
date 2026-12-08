# Resource & Token Optimization

- Use RTK (`rtk git status`, `rtk git diff`, `rtk cargo test`) for supported terminal commands; fall back to native output for deep diagnostics.
- Use `rg` / `agy-fast` for targeted searches before reading files.
- Read only relevant line ranges instead of full large files.
- Reuse existing `graphify-out/` graphs when present; verify against source files; do not rebuild graphs on every session.
- Keep global instructions compact (<= 4096 bytes) and load skills on demand.
