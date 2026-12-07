# Getting Started with AgentOS Alpha

## Prerequisites
- Rust toolchain (`stable`, `rustfmt`, `clippy`) for building from source.
- Installed authorized tools as needed: `omp`, `rtk`, `rg`, `uv`, `graphify`, `commandcode`, `codex`.

## Bootstrap (Windows)
```powershell
.\bootstrap\install.ps1
# Review dry-run sync plan, then apply:
.\bootstrap\install.ps1 -Apply
```

## Bootstrap (macOS / Linux)
```bash
./bootstrap/install.sh
./bootstrap/install.sh --apply
```

## Common Workflow
```bash
agentos doctor
agentos sync --dry-run
agentos sync --apply

cd my-project
agentos init
agentos use --domain backend --execution balanced
agentos context
agentos run --minimal "Inspect the repo and summarize build commands"
agentos sessions list
agentos resume <session-id> "Continue with the next step"
```
