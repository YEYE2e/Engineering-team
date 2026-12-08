use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "agentos",
    version,
    about = "AgentOS — Native Rust AI Development Infrastructure"
)]
pub struct Cli {
    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    pub json: bool,

    /// Path to the AgentOS repository root
    #[arg(long, global = true, env = "AGENTOS_REPO")]
    pub repo: Option<PathBuf>,

    /// Path to AgentOS local data/state home
    #[arg(long, global = true, env = "AGENTOS_HOME")]
    pub home: Option<PathBuf>,

    /// Path to target user home for sync/detection (defaults to OS home)
    #[arg(long, global = true, env = "AGENTOS_TARGET_HOME")]
    pub target_home: Option<PathBuf>,

    /// Enable verbose diagnostic logging
    #[arg(short, long, global = true)]
    pub verbose: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Prepare local AgentOS home and verify repository pointer
    Install,
    /// Run health, tool, adapter, security, and skill diagnostics
    Doctor,
    /// Show active workspace, profile, runtime, and session summary
    Status,
    /// Preview or apply declarative configuration & skill sync
    Sync(SyncArgs),
    /// Restore a previous sync backup
    Rollback(RollbackArgs),
    /// Check pinned tool and upstream versions against local environment
    Update(UpdateArgs),
    /// Inspect declarative tool manifests and live detection
    Tools {
        #[command(subcommand)]
        action: ToolsSubcommand,
    },
    /// List, validate, and sync Agent Skills
    Skills {
        #[command(subcommand)]
        action: SkillsSubcommand,
    },
    /// List preserved engineering agents
    Agents {
        #[command(subcommand)]
        action: AgentsSubcommand,
    },
    /// List machine, domain, and execution profiles
    Profiles {
        #[command(subcommand)]
        action: ProfilesSubcommand,
    },
    /// Apply machine, domain, or execution profiles to the current project
    Use(UseArgs),
    /// Show configured AI providers and local CLI authentication status
    Providers {
        #[command(subcommand)]
        action: ProvidersSubcommand,
    },
    /// Deterministically resolve role-to-harness routing using live auth, capabilities, and budgets
    Route(RouteArgs),
    /// List discovered/authorized models from OMP
    Models {
        #[command(subcommand)]
        action: ModelsSubcommand,
    },
    /// Initialize .agentos/ and project context in a directory
    Init(InitArgs),
    /// Display resolved project context, effective config, and provenance
    Context(ContextArgs),
    /// Execute a task via OMP RPC or Command Code
    Run(RunArgs),
    /// Manage persisted AgentOS sessions
    Sessions {
        #[command(subcommand)]
        action: SessionsSubcommand,
    },
    /// Resume a persisted OMP session by ID
    Resume(ResumeArgs),
}

#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Preview sync plan without modifying files (default if --apply is omitted)
    #[arg(long)]
    pub dry_run: bool,
    /// Apply the sync plan with automatic backups
    #[arg(long)]
    pub apply: bool,
    /// Overwrite externally modified targets (after creating backup)
    #[arg(long)]
    pub force: bool,
    /// Recover an interrupted sync transaction
    #[arg(long)]
    pub recover: bool,
}

#[derive(Debug, Args)]
pub struct RollbackArgs {
    /// Specific backup ID to restore (defaults to latest)
    #[arg(long)]
    pub id: Option<String>,
    /// Discard post-sync edits on newly created files when rolling back
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct RouteArgs {
    /// Engineering role to route (planner, orchestrator, worker, reviewer, explorer)
    #[arg(long, default_value = "worker")]
    pub role: String,
    /// Execution profile (economy, balanced, quality, endurance)
    #[arg(long, default_value = "balanced")]
    pub profile: String,
    /// Required harness capabilities (repeatable, e.g. --capability json-stream)
    #[arg(long = "capability")]
    pub capabilities: Vec<String>,
    /// Explicit reasoning level override (low, medium, high)
    #[arg(long)]
    pub reasoning: Option<String>,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Check pinned versions against installed tools
    #[arg(long)]
    pub check: bool,
}

#[derive(Debug, Subcommand)]
pub enum ToolsSubcommand {
    /// List all tools and their live detection status
    List,
    /// Inspect a single tool manifest and detection details
    Inspect { tool: String },
}

#[derive(Debug, Subcommand)]
pub enum SkillsSubcommand {
    /// List all centralized skills
    List,
    /// Validate skill frontmatter, size, and exclusion rules
    Validate,
    /// Sync skills to target home (.agents/skills)
    Sync(SyncArgs),
}

#[derive(Debug, Subcommand)]
pub enum AgentsSubcommand {
    /// List all preserved bots and their shared policies
    List,
}

#[derive(Debug, Subcommand)]
pub enum ProfilesSubcommand {
    /// List available machine, domain, and execution profiles
    List,
}

#[derive(Debug, Args)]
pub struct UseArgs {
    /// Shorthand profile name (auto-detects machine/domain/execution)
    pub profile: Option<String>,
    /// Machine profile name
    #[arg(long)]
    pub machine: Option<String>,
    /// Domain profile name
    #[arg(long)]
    pub domain: Option<String>,
    /// Execution profile name
    #[arg(long)]
    pub execution: Option<String>,
    /// Target project directory (defaults to current directory)
    #[arg(long)]
    pub path: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum ProvidersSubcommand {
    /// Show provider metadata and local auth status
    Status,
}

#[derive(Debug, Subcommand)]
pub enum ModelsSubcommand {
    /// List models from OMP
    List {
        /// Filter by provider ID
        #[arg(long)]
        provider: Option<String>,
        /// Show only models for locally authorized providers
        #[arg(long)]
        authorized_only: bool,
    },
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Target directory to initialize (defaults to current directory)
    #[arg(long)]
    pub path: Option<PathBuf>,
    /// Overwrite existing AGENTS.md instead of writing .agentos/AGENTS.proposal.md
    #[arg(long)]
    pub force_agents: bool,
}

#[derive(Debug, Args)]
pub struct ContextArgs {
    /// Project directory to inspect (defaults to current directory)
    #[arg(long)]
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RunRuntime {
    Omp,
    Commandcode,
    Codex,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Prompt to execute
    pub prompt: String,
    /// Working directory for execution (defaults to current directory)
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Explicit model selector (e.g. openai-codex/gpt-5.3-codex)
    #[arg(long)]
    pub model: Option<String>,
    /// Reasoning effort level (low, medium, high)
    #[arg(long)]
    pub effort: Option<String>,
    /// Execution profile override
    #[arg(long)]
    pub profile: Option<String>,
    /// Use minimal OMP config overlay and disable optional extensions/LSP
    #[arg(long)]
    pub minimal: bool,
    /// Explicit lowercase UUID session ID
    #[arg(long)]
    pub session_id: Option<String>,
    /// Directory where OMP stores session transcripts
    #[arg(long)]
    pub session_dir: Option<PathBuf>,
    /// Maximum conversation turns for Command Code headless mode
    #[arg(long)]
    pub max_turns: Option<u32>,
    /// OMP --max-time cap (e.g. 60, 5m)
    #[arg(long)]
    pub max_time: Option<String>,
    /// OMP --max-cost cap in USD
    #[arg(long)]
    pub max_cost: Option<f64>,
    /// Client wait timeout in seconds (defaults to profile budget)
    #[arg(long)]
    pub timeout: Option<u64>,
    /// Runtime to execute with (defaults to deterministic router selection)
    #[arg(long, value_enum)]
    pub runtime: Option<RunRuntime>,
    /// Engineering role for deterministic routing (worker, planner, reviewer, explorer, orchestrator)
    #[arg(long, default_value = "worker")]
    pub role: String,
    /// Restrict workspace writes (read-only sandbox/permission mode)
    #[arg(long)]
    pub read_only: bool,
    /// Explicitly authorize relaxing non-security profile limits
    #[arg(long)]
    pub allow_policy_override: bool,
    /// Optional task ID to associate with this session
    #[arg(long)]
    pub task_id: Option<String>,
    /// Write a structured handoff summary file after execution
    #[arg(long)]
    pub handoff: Option<PathBuf>,
    /// Print launch plan without spawning the runtime
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Subcommand)]
pub enum SessionsSubcommand {
    /// List recent persisted sessions
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Debug, Args)]
pub struct ResumeArgs {
    /// AgentOS session ID to reopen or recover
    pub session_id: String,
    /// Optional continuation prompt
    pub prompt: Option<String>,
    /// Use minimal OMP config overlay
    #[arg(long)]
    pub minimal: bool,
    /// Optional explicit model selector
    #[arg(long)]
    pub model: Option<String>,
    /// Reasoning effort level override (low, medium, high)
    #[arg(long)]
    pub effort: Option<String>,
    /// Execution profile override
    #[arg(long)]
    pub profile: Option<String>,
    /// Working directory override (requires --confirm-cwd if different from original)
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Confirm continuing in a directory different from the original session directory
    #[arg(long)]
    pub confirm_cwd: bool,
    /// Directory where OMP stores session transcripts
    #[arg(long)]
    pub session_dir: Option<PathBuf>,
    /// Client RPC wait timeout in seconds (defaults to restored policy)
    #[arg(long)]
    pub timeout: Option<u64>,
    /// OMP --max-time cap (e.g. 60, 5m)
    #[arg(long)]
    pub max_time: Option<String>,
    /// Restrict workspace writes (read-only mode)
    #[arg(long)]
    pub read_only: bool,
    /// Explicitly authorize relaxing non-security profile limits
    #[arg(long)]
    pub allow_policy_override: bool,
    /// Print restored policy and recovery plan without spawning runtime
    #[arg(long)]
    pub dry_run: bool,
}
