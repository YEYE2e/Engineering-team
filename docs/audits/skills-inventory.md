# Real Skills Inventory & Conflict Resolution (`~/.agents/skills`)

- **Audited Directory**: `~/.agents/skills` (Windows host, 2026-12-07)
- **Total Entries**: **39 skills** + **1 shared helper directory (`_shared`)**
- **Policy**: Read-only inventory. **Zero user skills deleted.** No third-party or private content copied into AgentOS without explicit license/redistribution verification.

---

## 1. Conflict Analysis: `agent-optimization/SKILL.md`

`agentos sync --dry-run` detected **1 conflict**:
- **Local**: `~/.agents/skills/agent-optimization/SKILL.md` (845 bytes)
- **Repo (v0.1.0)**: `skills/global/agent-optimization/SKILL.md` (727 bytes)

### Side-by-Side Comparison

| Optimization Area | Existing Local (`~/.agents/skills`) | Repo v0.1.0 | Merged Canonical v0.1.1 (`skills/global/agent-optimization/SKILL.md`) |
|---|---|---|---|
| **RTK** | Prefer RTK; fallback to native; preserve full output for diagnostics | Prefer RTK (`git status`, `git diff`, `cargo test`); native for full diagnostics | Preserves both: explicit examples (`git status`, `git diff`, `git log -5`, `cargo test`, `npm test`), fallback rule, and unfiltered diagnostics rule |
| **Graphify** | Prefer existing graphs; verify against source; never rebuild unnecessarily | Prefer `graphify-out/`; verify against source; never rebuild unnecessarily | Preserved in full |
| **Ripgrep (`rg`)** | Use ripgrep; avoid full repo scans | Use `rg` or `agy-fast`; read only relevant ranges | Preserved in full |
| **Context7** | Not explicitly named (general "Avoid redundant MCP calls") | Not explicitly named | Explicitly added on-demand `Context7` guidance + redundant MCP call avoidance |
| **agy-fast** | Not named | Mentioned briefly | Explicitly includes `agy-fast` batching (`batch_search`, `quick_outline`, `read_slices`) |
| **Verification** | Never sacrifice correctness; report actual tool execution and errors | Never sacrifice correctness/security; report exact commands and outcomes | Preserves all integrity rules |

### Safe Resolution Procedure (Without Blind `--force`)

1. Inspect diff between `~/.agents/skills/agent-optimization/SKILL.md` and `skills/global/agent-optimization/SKILL.md`:
   ```powershell
   git diff --no-index "$env:USERPROFILE\.agents\skills\agent-optimization\SKILL.md" "skills\global\agent-optimization\SKILL.md"
   ```
2. Preview sync plan:
   ```powershell
   agentos sync --dry-run
   ```
3. Once the diff is approved, apply with automatic timestamped backup (reversible via `agentos rollback`):
   ```powershell
   agentos sync --apply --force
   ```

---

## 2. Complete Inventory of `~/.agents/skills`

| ID | Name | Purpose | Domain | Origin | License | Dependencies | Compatibility | Status | Duplicates / Overlap | Centralization Recommendation |
|---|---|---|---|---|---|---|---|---|---|---|
| `agent-optimization` | `agent-optimization` | Terminal, search, context & token hygiene | Global / Core | Own (User) | Own (MIT in AgentOS) | `rtk`, `rg`, `graphify`, `agy-fast`, `context7` | All harnesses | Active (Conflict) | Overlaps repo `skills/global/agent-optimization` | **Canonicalize in AgentOS** (merged in v0.1.1) |
| `aspnet-core` | `aspnet-core` | ASP.NET Core / Blazor / Minimal APIs guidance | Backend (.NET) | External (Official/Apache-2.0 `LICENSE.txt`) | Apache-2.0 | `.NET SDK` | All harnesses | Installed (local) | None | Keep external/local; do not vendor bulky assets |
| `branch-pr` | `branch-pr` | Gentle AI PRs with issue-first checks | Git / Workflow | External (`gentleman-programming`) | Apache-2.0 | `git`, `gh` | All harnesses | Installed (local) | None | External reference only (repo-specific workflow) |
| `code-review-and-quality` | `code-review-and-quality` | Multi-axis pre-merge code review | Quality / Review | External / Local | Unspecified | None | All harnesses | Installed (local) | Overlaps `bots/sentinel.md` & `quality-assurance` | Keep local until license confirmed |
| `computer-use` | `orca-computer-use` | Symlink -> `orca-computer-use` | GUI / Orca | External (Orca) | Unspecified | `orca` | Orca only | Active (Symlink) | **Exact duplicate symlink** of `orca-computer-use` | Do not import (symlink alias) |
| `context7-mcp` | `context7-mcp` | Library/framework API docs via Context7 MCP | Documentation | External (Context7) | Unspecified | Context7 MCP | Antigravity / OMP | Installed (local) | Overlaps `find-docs` + Gemini `context7` plugin | Keep external/plugin-managed |
| `cua-driver` | `cua-driver` | Symlink -> `~/.cua-driver/skills/cua-driver` | GUI Automation | External (`cua-driver`) | Unspecified | `cua-driver` CLI/MCP | Cross-platform GUI | Active (Symlink) | Overlaps `orca-computer-use` | Keep tool-managed symlink |
| `debugging-and-error-recovery` | `debugging-and-error-recovery` | Systematic root-cause debugging | Debugging | External / Local | Unspecified | None | All harnesses | Installed (local) | Overlaps `bots/medic.md` | Keep local until provenance/license confirmed |
| `design-taste-frontend` | `design-taste-frontend` | Anti-slop frontend design (88.5 KB) | Frontend / UI | External / Local | Unspecified | None | All harnesses | Installed (Oversized >16KB) | Overlaps `frontend-ui-engineering` & `bots/pixel.md` | Keep local; exceeds progressive-disclosure 16KB cap |
| `ego-browser` | `ego-browser` | Symlink -> `~/.local/share/ego/ego-skills` | Browser | External (`ego`) | Unspecified | `ego` | Local tool | Active (Symlink) | Overlaps `playwright-cli` | Keep tool-managed symlink |
| `find-docs` | `find-docs` | Up-to-date library docs & API references | Documentation | External / Local | Unspecified | Docs MCP/Web | All harnesses | Installed (local) | Overlaps `context7-mcp` | Keep local (uses multiline YAML `>-`) |
| `find-skills` | `find-skills` | Discover and install external skills | Meta / Skills | External / Local | Unspecified | Skills CLI | All harnesses | Installed (local) | None | Keep local |
| `frontend-ui-engineering` | `frontend-ui-engineering` | Production accessible responsive UIs | Frontend / UI | External / Local | Unspecified | None | All harnesses | Installed (local) | Overlaps `design-taste-frontend` & `bots/pixel.md` | Keep local until license confirmed |
| `graphify` | `graphify` | Codebase knowledge graph queries (47.3 KB) | Architecture | External (`graphifyy`) | MIT (upstream) | `graphify` (`uv`) | All harnesses | Installed (tool-managed) | Duplicate in `~/.gemini/config/skills/graphify` | Keep tool-managed via `graphify install`; reference in `tools/graphify/` |
| `issue-creation` | `issue-creation` | Evidence-based GitHub issue creation | Workflow / GitHub | External (`gentleman-programming`) | Apache-2.0 | `gh` | All harnesses | Installed (local) | None | Keep external |
| `orca-cli` | `orca-cli` | Operate Orca worktrees, terminals & browser | Orca / Infra | External (Orca) | Unspecified | `orca` CLI | Orca only | Installed (local) | None | Keep Orca-managed |
| `orca-computer-use` | `orca-computer-use` | Background GUI control via `orca computer` | GUI / Orca | External (Orca) | Unspecified | `orca` CLI | Orca only | Installed (local) | Alias `computer-use` points here | Keep Orca-managed |
| `orchestration` | `orchestration` | Run work in separate Orca worker agents | Orchestration | External (Orca) | Unspecified | `orca` CLI | Orca only | Installed (local) | Overlaps AgentOS `skills/orchestration/orchestrate` | Keep separate (Orca-specific vs harness-agnostic AgentOS) |
| `pdf` | `pdf` | Read/create/visually inspect PDFs | Documents | External (`LICENSE.txt`) | Apache-2.0 | Poppler, Python (`pypdf`, `pdfplumber`, `reportlab`) | All harnesses | Installed (local) | None | Keep external/local |
| `performance-optimization` | `performance-optimization` | Frontend/backend/DB profiling & perf | Performance | External / Local | Unspecified | None | All harnesses | Installed (local) | Overlaps `bots/turbo.md` | Keep local until license confirmed |
| `playwright-cli` | `playwright-cli` | Browser automation & E2E via `playwright-cli` | QA / Browser | External (Microsoft) | Apache-2.0 (upstream) | `playwright-cli` | All harnesses | Installed (local) | Overlaps `ego-browser` | Keep external; manifested in `tools/playwright/` |
| `sdd-apply` | `sdd-apply` | SDD implementation phase | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-archive` | `sdd-archive` | SDD delta spec archival (22.5 KB) | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-design` | `sdd-design` | SDD technical design phase | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-explore` | `sdd-explore` | SDD exploration phase | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-init` | `sdd-init` | SDD workspace initialization | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-onboard` | `sdd-onboard` | SDD onboarding walkthrough | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-propose` | `sdd-propose` | SDD change proposal phase | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-research` | `sdd-research` | SDD source-backed research phase | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-spec` | `sdd-spec` | SDD delta specs authoring | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-tasks` | `sdd-tasks` | SDD task breakdown phase | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `sdd-verify` | `sdd-verify` | SDD verification phase | SDD Workflow | External (`gentleman-programming`) | MIT | `_shared/` | SDD orchestrator | Installed (local) | Part of 11-skill SDD suite | Keep external suite intact |
| `security-and-hardening` | `security-and-hardening` | OWASP, input handling & supply-chain hardening | Security | External / Local | Unspecified | None | All harnesses | Installed (local) | Overlaps `bots/guardian.md` | Keep local until license confirmed |
| `skill-creator` | `skill-creator` | Author LLM-first skills with valid frontmatter | Meta / Skills | External (`gentleman-programming`) | Apache-2.0 | None | All harnesses | Installed (local) | None | Keep external |
| `skill-improver` | `skill-improver` | Audit and upgrade existing skills | Meta / Skills | External (`gentleman-programming`) | Apache-2.0 | None | All harnesses | Installed (local) | None | Keep external |
| `skill-registry` | `skill-registry` | Index available skills by trigger and path | Meta / Skills | External (`gentleman-programming`) | MIT | None | All harnesses | Installed (local) | None | Keep external |
| `systemic-issue-triage` | `systemic-issue-triage` | Root-class issue triage | Maintenance | External (`Alan-TheGentleman`) | Apache-2.0 | None | All harnesses | Installed (local) | None | Keep external |
| `test-driven-development` | `test-driven-development` | Red-green-refactor TDD workflow | Testing / QA | External / Local | Unspecified | None | All harnesses | Installed (local) | Overlaps `bots/verify.md` | Keep local until license confirmed |
| `work-unit-commits` | `work-unit-commits` | Reviewable work-unit commit planning | Git / Workflow | External (`gentleman-programming`) | Apache-2.0 | `git` | All harnesses | Installed (local) | None | Keep external |
| `_shared` | *(helper dir)* | Shared contracts for SDD skills (no `SKILL.md`) | SDD Support | External (`gentleman-programming`) | MIT | Used by `sdd-*` | SDD suite | Support dir | Not a standalone skill | Preserve untouched |

---

## 3. Canonical AgentOS Skills Governance

AgentOS serves as the **canonical source of truth** exclusively for the **9 own/approved skills** under `skills/`:
- **Global (6)**: `agent-optimization`, `context-management`, `memory-management`, `quality-assurance`, `source-verification`, `task-management`.
- **Orchestration (3)**: `checkpoint-recovery`, `model-routing`, `orchestrate`.

All other 38 skills in `~/.agents/skills` remain **user/external-managed** and are never modified or deleted by `agentos sync` or `agentos rollback`.
