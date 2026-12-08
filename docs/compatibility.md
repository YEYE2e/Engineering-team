# Platform & Harness Compatibility (v0.1.1)

## Platform Matrix

| Platform | Verification Status | Notes |
|---|---|---|
| **Windows 11 (x86_64 MSVC)** | **Verified locally** | Built & tested with `rustc 1.100.1` + VS BuildTools MSVC (`cargo fmt`, `clippy`, `test`, `release --locked`, live tool/provider probes, 5x benchmark) |
| **macOS (Apple Silicon)** | **Designed / CI-configured — NOT YET EXECUTED** | Portable path handling, Unix `0o111` executable bit checks, `safe_join` Unix symlink test, `bootstrap/install.sh`, and GitHub Actions `macos-15` matrix implemented; awaiting live run on macOS runner or physical Mac |

## Harness & Worker Matrix

| Harness / Tool | Integration Level (v0.1.1) | Auth & Verification Notes |
|---|---|---|
| **Oh My Pi (`omp` v19.4.8)** | Primary RPC v1/v2 runtime (`agentos run`, `resume`) | Live RPC handshake, `get_state`, `get_available_models`, `set_model`, bounded frame reading, 9 mock protocol tests, distinct `reopen_completed` vs `recover_interrupted` |
| **Command Code (`v1.95.0`)** | Headless `-p --output-format json` worker adapter | Avoids `system32\cmd.exe` on Windows; real `commandcode status` auth check (`Command Code Go`); timeout, `--max-turns`, `--effort`, session persistence & handoff verified via controlled fixture |
| **OpenAI Codex (`v0.174.0`)** | Headless `codex exec --json` worker/reviewer adapter | Real `codex login status` stderr/stdout auth check (`ChatGPT Plus`); sandboxed `workspace-write` execution, timeout, JSONL thread ID persistence & handoff verified via controlled fixture |
| **Google Antigravity** | Planner & global rules | Preserves compact `~/.gemini/GEMINI.md` and `agy-fast`/`context7` plugins |
| **Orca** | Prompt compiler | `scripts/build-prompts.ps1` and 12-bot roster preserved |
| **T3 Code** | ACP target (declarative) | Interoperates via `omp acp` / `commandcode acp` |

Excluded by policy: OpenCode, Claude Code, Headroom, CodeGraph, Claude-mem.
