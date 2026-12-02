# Project Context — <Project Name>

> Copy this file to `projects/<project-name>/context.md` (and optionally to the target repository root as `context.md` or `AGENTS.md`) so every bot immediately knows the project's stack, commands, and guardrails.

## 1. Overview

- **Project Name**: `<name>`
- **Purpose**: `<1-2 sentence summary of what this project does>`
- **Repository**: `<repo path or URL>`
- **Default Protected Branch**: `main`

## 2. Tech Stack & Architecture

- **Languages / Runtimes**: `<e.g., C# / .NET 9, TypeScript / Node 22, Python 3.12>`
- **Frameworks**: `<e.g., ASP.NET Core, Next.js, FastAPI>`
- **Database / Persistence**: `<e.g., PostgreSQL, SQL Server, SQLite, Redis>`
- **Architecture Style**: `<e.g., Clean Architecture, Vertical Slices, Modular Monolith>`
- **Key Directories**:
  - `<src/api/>` — `<responsibility>`
  - `<src/core/>` — `<responsibility>`
  - `<src/web/>` — `<responsibility>`
  - `<tests/>` — `<responsibility>`

## 3. Verification Commands

Use these exact commands to validate changes (do not invent alternatives):

```bash
# Install dependencies
<command>

# Build / Compile
<command>

# Lint & Format Check
<command>

# Typecheck
<command>

# Unit Tests
<command>

# Integration / E2E Tests
<command>
```

## 4. Project Conventions & Skills

- **Naming & Code Style**: `<e.g., PascalCase for C# types, camelCase for TS>`
- **Commit Style**: Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `chore:`)
- **UI / Design System**: `<e.g., Tailwind + shadcn/ui, tokens in src/styles/tokens.css>`
- **Recommended Skills**: `<e.g., aspnet-core, playwright-cli, frontend-ui-engineering>`

## 5. Sensitive Zones & Constraints

Changes touching any of the areas below require extra scrutiny (route to `Guardian` or `Data` before merge):

- **Auth & Permissions**: `<paths>`
- **Database Migrations**: `<paths + migration rules>`
- **External Integrations / Webhooks / Billing**: `<paths>`
- **Secrets & Config**: `<e.g., .env.example is the contract; never commit .env*>`
- **Explicit Non-Goals / Do Not Touch**: `<legacy paths or frozen modules>`
