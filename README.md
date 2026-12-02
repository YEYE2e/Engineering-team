# Engineering Team — Universal AI Bot Roster

A portable, language-agnostic, and AI-provider-agnostic virtual engineering team designed for **Orca Bots** (or any Agentic Development Environment).

Instead of creating separate bots per programming language, bots are organized by **engineering responsibility** across the software delivery lifecycle. Project-specific stacks, commands, and conventions stay isolated inside each project's context and skills.

## Architecture: 4-Layer Separation

| Layer | Responsibility | Where It Lives |
| :--- | :--- | :--- |
| **Bot** | *What* role, boundaries, workflow, and output contract apply | `bots/*.md` |
| **Shared Policy** | Universal engineering, orchestration, security, and DoD rules | `shared/*.md` |
| **Skill** | *How* to execute stack- or tool-specific workflows (e.g., ASP.NET, Playwright) | Agent/repo skills |
| **Project Context** | Repo-specific stack, build/test commands, architecture, and constraints | `projects/<name>/` or target repo |

## Repository Structure

```text
engineering-team/
├── bots/
│   ├── atlas.md          # Phase 1 — Orchestrator
│   ├── architect.md      # Phase 1 — Architecture & specs
│   ├── builder.md        # Phase 1 — General implementation
│   ├── sentinel.md       # Phase 1 — Independent code review (read-only)
│   ├── verify.md         # Phase 1 — QA & test automation
│   ├── medic.md          # Phase 2 — Root-cause debugging
│   ├── guardian.md       # Phase 2 — Security & supply-chain audit
│   ├── pixel.md          # Phase 2 — Frontend & UI/UX
│   ├── data.md           # Phase 2 — Databases & migrations
│   ├── turbo.md          # Phase 3 — Profiling & performance
│   ├── forge.md          # Phase 3 — DevOps, CI/CD & releases
│   └── scribe.md         # Phase 3 — Docs, ADRs & changelogs
├── shared/
│   ├── engineering-standards.md
│   ├── orchestration-policy.md
│   ├── security-policy.md
│   └── definition-of-done.md
├── scripts/
│   └── build-prompts.ps1 # Compiles bots + shared policies into dist/*.md
├── dist/                 # Generated standalone prompts ready to paste into Orca
└── projects/
    ├── _template/
    │   └── context.md    # Reusable template for any new project
    ├── dms/
    └── other-projects/
```

## Bot Roster & Rollout Phases

Roll out incrementally: configure **Phase 1** first, validate it on real tasks, then enable Phase 2 and Phase 3.

### Phase 1 — Core Team (Daily Use)
| Bot | Role | Mode |
| :--- | :--- | :--- |
| **Atlas** | Orchestrator: triages tasks, partitions work, coordinates worktrees, verifies evidence | Coordinates |
| **Architect** | Turns requirements into specs, contracts, acceptance criteria, and plans | Plan-only |
| **Builder** | Implements features/fixes and writes unit/integration tests | Writes code |
| **Sentinel** | Independent diff and architecture reviewer | Read-only |
| **Verify** | Runs and authors unit, integration, and E2E/regression tests | Tests only |

### Phase 2 — Specialists (On Demand & Sensitive Flows)
| Bot | Role | Mode |
| :--- | :--- | :--- |
| **Medic** | Reproduces failures, isolates root cause, applies minimal fix + regression test | Surgical fix |
| **Guardian** | Audits auth, APIs, secrets, and dependencies/CVEs | Audit-first |
| **Pixel** | Builds accessible, responsive UI aligned with the project's design system | Writes UI |
| **Data** | Designs schemas, safe migrations, query plans, and indexes | Persistence |

### Phase 3 — Operations & Maintenance
| Bot | Role | Mode |
| :--- | :--- | :--- |
| **Turbo** | Profiles bottlenecks and delivers measured before/after optimizations | Benchmark-driven |
| **Forge** | Maintains CI/CD, containers, Git workflows, and release readiness | Infra/CI |
| **Scribe** | Updates READMEs, API docs, ADRs, changelogs, and session context | Docs only |

## Execution Modes

`Atlas` selects the lightest mode that safely satisfies the task (details in `shared/orchestration-policy.md`):

- **`FAST` (1–2 bots)**: Localized fixes, minor UI tweaks, small utilities (`Atlas` -> `Builder`/`Pixel`/`Medic`).
- **`DELEGATED` (3–4 bots)**: Medium features, integrations, refactors (`Architect` -> `Builder` -> `Sentinel`/`Verify`).
- **`ORCHESTRATED` (5+ bots)**: Full modules, schema migrations, auth/security changes (`Architect` -> parallel workers -> `Guardian`/`Sentinel` -> `Verify` -> `Scribe`).

Hard guardrails:
- Maximum **2 concurrent implementation workers** per task unless explicitly authorized.
- Never allow two workers to edit the same files simultaneously.
- Human approval is mandatory before merging to `main`, deploying, or running destructive migrations.

## Recommended Orca Automations

Automate around **high-signal events**, never on every commit (to avoid runaway token spend and alert noise):

| Trigger | Bot | Automated Action | Human Gate |
| :--- | :--- | :--- | :--- |
| **PR opened / updated (ready)** | `Sentinel` | Post read-only code & architecture review | Human merges |
| **PR ready for review** | `Verify` | Run test suites and report pass/fail evidence | Human merges |
| **CI pipeline fails** | `Medic` | Analyze failure logs and post root-cause report | Human approves fix |
| **Diff touches auth / deps / secrets** | `Guardian` | Run security & supply-chain audit | Blocks on Critical/High |
| **Issue labeled `approved`** | `Atlas` -> `Builder` | Implement in an isolated Git worktree and open draft PR | Human applies label & merges |
| **Release created** | `Scribe` | Draft changelog and update affected docs | Human approves PR |
| **Weekly schedule** | `Guardian` | Scan dependencies for new CVEs and open summary issue | Human prioritizes |

## Setting Up a Bot in Orca

Because Orca's **New bot** form takes a single prompt field (`Who it is and what it does`) and bots run inside other repositories where relative `shared/*.md` paths do not exist, edit only `bots/*.md` and `shared/*.md` as your DRY source of truth, then compile standalone prompts into `dist/`:

```powershell
# Compile all 12 bots into dist/*.md (with their referenced shared policies embedded)
.\scripts\build-prompts.ps1

# Compile a single bot and copy it straight to your Windows clipboard
.\scripts\build-prompts.ps1 -Bot atlas -Copy
```

Then in Orca:
1. Click **New bot**, set the **Name** (e.g., `Atlas`), pick **Computer** and **Agent**.
2. Paste the compiled content from `dist/<bot>.md` (or `Ctrl+V` after `-Copy`) into **Who it is and what it does**.
3. Assign a model tier appropriate to the role:
   - **High-reasoning models**: `Architect`, `Guardian`, `Atlas`, `Sentinel`, `Medic`, `Data`, `Turbo`.
   - **Fast / cost-efficient models**: `Builder`, `Pixel`, `Forge`, `Verify`, `Scribe` (escalating when tasks are complex).
4. Attach stack-specific skills per repository rather than hardcoding stack rules into the bot.

## Onboarding Any New Project

Every bot is instructed to read `context.md` (or `.engineering/context.md` / `AGENTS.md`) before planning, coding, reviewing, or running commands.

To onboard a new project:
1. Copy `projects/_template/context.md` to `projects/<project-name>/context.md` (and ideally place a copy at the target repository root as `context.md` or `AGENTS.md`).
2. Fill in the stack, architecture, exact build/lint/test commands, recommended skills, and sensitive zones.
