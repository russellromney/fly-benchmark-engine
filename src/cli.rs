use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "fly-bench")]
#[command(author = "Russell Romney <russellromney@gmail.com>")]
#[command(version)]
#[command(about = "Deploy any system to Fly.io, run benchmarks under real network conditions", long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Run a benchmark
    Run {
        /// Path to system configuration YAML
        #[arg(short, long)]
        system: PathBuf,

        /// Path to topology configuration YAML
        #[arg(short, long)]
        topology: PathBuf,

        /// Path to workload configuration YAML
        #[arg(short, long)]
        workload: PathBuf,

        /// Output file for results JSON (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Validate configuration without running benchmark
        #[arg(long, default_value = "false")]
        dry_run: bool,
    },

    /// Validate configuration files without running
    Validate {
        /// Path to system configuration YAML
        #[arg(short, long)]
        system: PathBuf,

        /// Path to topology configuration YAML
        #[arg(short, long)]
        topology: PathBuf,

        /// Path to workload configuration YAML
        #[arg(short, long)]
        workload: PathBuf,
    },

    /// Run in client mode (for multi-region benchmarking)
    ///
    /// Starts an HTTP server that accepts workload requests from the orchestrator.
    /// This is used when deploying benchmark clients to Fly.io regions.
    Client {
        /// Port to listen on
        #[arg(short, long, default_value = "8080")]
        port: u16,
    },

    /// Run in runner mode (for fast iteration with binary deployment)
    ///
    /// Extends client mode with the ability to accept binary deployments.
    /// Instead of rebuilding Docker images, upload binaries directly to the runner.
    ///
    /// Endpoints:
    ///   POST /deploy  - Deploy and run a binary
    ///   GET  /status  - Current process info
    ///   POST /stop    - Stop current process
    ///   POST /run     - Execute benchmark workload
    ///   GET  /health  - Health check
    Runner {
        /// Port to listen on
        #[arg(short, long, default_value = "4444")]
        port: u16,
    },

    /// Run in orchestrator mode (for remote benchmark coordination)
    ///
    /// Runs benchmark orchestration on Fly.io itself, eliminating local-to-Fly
    /// latency. The orchestrator coordinates runners over Fly's private network.
    ///
    /// Endpoints:
    ///   POST /benchmark - Start a benchmark job
    ///   GET  /status    - Get job status
    ///   GET  /result    - Get benchmark results
    ///   GET  /health    - Health check
    Orchestrator {
        /// Port to listen on
        #[arg(short, long, default_value = "4444")]
        port: u16,
    },

    /// Manage machine pools for fast benchmark iteration
    ///
    /// Pools allow pre-provisioning machines that can be reused across
    /// benchmark runs, significantly reducing startup time.
    Pool {
        #[command(subcommand)]
        command: PoolCommands,
    },

    /// Deploy a binary to a specific runner machine
    ///
    /// Deploys and runs a binary on a runner machine in the pool.
    /// The binary is uploaded via HTTP and started as a daemon process.
    ///
    /// Example:
    ///   fly-bench deploy \
    ///     --app my-pool \
    ///     --machine iad-1 \
    ///     --binary ./target/release/my-server \
    ///     --port 8080
    Deploy {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Machine name or ID to deploy to
        #[arg(short, long)]
        machine: String,

        /// Path to the binary to deploy
        #[arg(short, long)]
        binary: PathBuf,

        /// Port the binary will listen on
        #[arg(short, long)]
        port: u16,

        /// Environment variables (can be repeated, format: KEY=VALUE)
        #[arg(long = "env", value_parser = parse_env_var)]
        env: Vec<(String, String)>,

        /// Arguments to pass to the binary
        #[arg(long)]
        args: Option<String>,

        /// Health check path (e.g., "/health")
        #[arg(long)]
        health_path: Option<String>,
    },

    /// Check status of a specific runner machine
    ///
    /// Shows the current status of a runner including any running process,
    /// uptime, and health information.
    ///
    /// Example:
    ///   fly-bench status --app my-pool --machine iad-1
    Status {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Machine name or ID to check
        #[arg(short, long)]
        machine: String,

        /// Output format (table, json)
        #[arg(long, default_value = "table")]
        format: OutputFormat,
    },

    /// Stop the current process on a runner machine
    ///
    /// Sends a stop signal to the currently running process on the runner.
    /// By default uses graceful shutdown (SIGTERM), use --force for SIGKILL.
    ///
    /// Example:
    ///   fly-bench stop --app my-pool --machine iad-1
    ///   fly-bench stop --app my-pool --machine iad-1 --force
    Stop {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Machine name or ID
        #[arg(short, long)]
        machine: String,

        /// Force kill (SIGKILL) instead of graceful shutdown (SIGTERM)
        #[arg(long, default_value = "false")]
        force: bool,

        /// Timeout in seconds before SIGKILL (default: 10)
        #[arg(long, default_value = "10")]
        timeout: u32,
    },

    /// View logs from a runner machine
    ///
    /// Wrapper around `fly logs` for convenient log viewing from runner machines.
    /// Streams logs from the specified machine.
    ///
    /// Example:
    ///   fly-bench logs --app my-pool --machine iad-1
    ///   fly-bench logs --app my-pool --machine iad-1 --follow
    Logs {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Machine name or ID
        #[arg(short, long)]
        machine: String,

        /// Follow log output (stream continuously)
        #[arg(short, long, default_value = "false")]
        follow: bool,
    },

    /// Run Distributed Systems Testing (DST) across multiple machines
    ///
    /// Distributes DST workloads (redlite-dst) across pool machines in parallel.
    /// Automatically calculates seed ranges per machine and aggregates results.
    ///
    /// Example:
    ///   fly-bench dst \
    ///     --app my-pool \
    ///     --binary ./redlite-dst \
    ///     --command properties \
    ///     --seeds 100000 \
    ///     --machines 10
    Dst {
        /// Pool app name
        #[arg(long)]
        app: String,

        /// Path to DST binary (must be Linux x86-64)
        #[arg(long)]
        binary: PathBuf,

        /// DST command to run (properties, simulate, chaos, etc.)
        #[arg(long)]
        command: String,

        /// Total number of seeds to test
        #[arg(long, default_value = "1000")]
        seeds: u64,

        /// Number of machines to use (default: all available in pool)
        #[arg(long)]
        machines: Option<usize>,

        /// Output file for results JSON (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Additional arguments to pass to DST binary
        #[arg(long)]
        args: Option<String>,
    },

    /// Run a matrix of configuration variations
    ///
    /// Tests multiple configuration combinations automatically. Each variable
    /// can have multiple values, and all combinations are tested (Cartesian product).
    ///
    /// Example:
    ///   fly-bench matrix \
    ///     --app my-pool \
    ///     --server-binary ./my-server \
    ///     --server-port 8080 \
    ///     --workload workload.yaml \
    ///     --variables "cpu=2,4,8" \
    ///     --variables "memory_mb=256,512"
    ///
    /// This would test 6 combinations (3x2) and report the best configuration.
    Matrix {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Path to the server binary to deploy
        #[arg(long)]
        server_binary: PathBuf,

        /// Port the server binary listens on
        #[arg(long, default_value = "8080")]
        server_port: u16,

        /// Path to workload configuration YAML
        #[arg(short, long)]
        workload: PathBuf,

        /// Path to system configuration YAML (optional, supports variable substitution)
        /// Variables in the format ${var} or ${var:default} will be replaced
        #[arg(long)]
        system: Option<PathBuf>,

        /// Path to topology configuration YAML (optional, supports variable substitution)
        /// Variables in the format ${var} or ${var:default} will be replaced
        #[arg(long)]
        topology: Option<PathBuf>,

        /// Variable definitions (format: name=val1,val2,val3)
        /// Can be specified multiple times for multiple variables
        #[arg(long = "variables", value_parser = parse_matrix_variable)]
        variables: Vec<(String, Vec<String>)>,

        /// Comma-separated list of regions for server machines
        #[arg(long, value_delimiter = ',', default_value = "iad")]
        server_regions: Vec<String>,

        /// Comma-separated list of regions for client machines
        /// If not specified, uses the same regions as server
        #[arg(long, value_delimiter = ',')]
        client_regions: Option<Vec<String>>,

        /// Environment variables for the server (can be repeated)
        /// Format: KEY=VALUE (supports ${var} substitution from matrix variables)
        #[arg(long = "server-env", value_parser = parse_env_var)]
        server_env: Vec<(String, String)>,

        /// Arguments to pass to the server binary (supports ${var} substitution)
        #[arg(long = "server-args")]
        server_args: Option<String>,

        /// Health check path for the server (e.g., "/health")
        #[arg(long)]
        server_health_path: Option<String>,

        /// Preview matrix without executing (dry run)
        #[arg(long, default_value = "false")]
        dry_run: bool,

        /// Run matrix cells in parallel (default: 1 = sequential)
        /// Set to N to run up to N cells concurrently using available machines.
        /// If more cells than machines, cells are queued.
        #[arg(long, default_value = "1")]
        parallel: usize,

        /// Metric to optimize for
        #[arg(long, value_enum, default_value = "p99")]
        optimize: OptimizeMetric,

        /// Output file for results JSON (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Output format (table, json)
        #[arg(long, default_value = "table")]
        format: OutputFormat,

        /// Disable SSE streaming for real-time progress (use polling mode)
        #[arg(long, default_value = "false")]
        no_stream: bool,

        /// Use orchestrator for runs (proper architecture: CLI → Orchestrator → Runner)
        /// Requires a {app}-orchestrator app to be running
        #[arg(long, default_value = "false")]
        use_orchestrator: bool,
    },

    /// Run a code package (Python/Node.js) on pool machines
    ///
    /// Packages a directory as a tarball, uploads to Tigris, and executes on
    /// pool machines with setup commands for dependency installation.
    ///
    /// Example (Python benchmark):
    ///   fly-bench package-run \
    ///     --app my-pool \
    ///     --package ./redlite-bench/implementations/python \
    ///     --setup "pip install ." \
    ///     --run "python -m redlite_bench.cli run -u :memory: -f scenarios.yaml -q --format json" \
    ///     --machines 3
    PackageRun {
        /// Pool app name
        #[arg(long)]
        app: String,

        /// Path to package directory to upload
        #[arg(long)]
        package: PathBuf,

        /// Setup commands (can be specified multiple times)
        #[arg(long = "setup", value_name = "COMMAND")]
        setup_commands: Vec<String>,

        /// Main command to run
        #[arg(long)]
        run: String,

        /// Number of machines to use (default: 1)
        #[arg(long, default_value = "1")]
        machines: usize,

        /// Working directory relative to package root (default: auto-detect)
        #[arg(long)]
        workdir: Option<String>,

        /// Timeout in seconds (default: 300)
        #[arg(long, default_value = "300")]
        timeout: u32,

        /// Output file for results JSON (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Include additional files in the package (can be specified multiple times)
        #[arg(long = "include", value_name = "PATH")]
        include: Vec<PathBuf>,
    },

    /// Compare two benchmark results side-by-side
    ///
    /// Loads benchmark results from JSON files or fetches by run ID from a pool's
    /// orchestrator database, then displays a comparison table showing differences.
    ///
    /// Example (file comparison):
    ///   fly-bench compare baseline.json candidate.json
    ///
    /// Example (run ID comparison):
    ///   fly-bench compare run_abc123 run_def456 --pool my-pool
    ///
    /// Example (mixed):
    ///   fly-bench compare baseline.json run_def456 --pool my-pool --format markdown
    Compare {
        /// Baseline result (file path or run ID)
        baseline: String,

        /// Candidate result (file path or run ID)
        candidate: String,

        /// Pool app name (required when using run IDs)
        /// Used to connect to the orchestrator database
        #[arg(long)]
        pool: Option<String>,

        /// Output format
        #[arg(long, value_enum, default_value = "table")]
        format: CompareFormat,
    },
}

#[derive(Subcommand)]
pub enum PoolCommands {
    /// Quick setup of a benchmark pool (interactive)
    ///
    /// Creates a complete pool from scratch with sensible defaults:
    /// - Creates Fly app and volume
    /// - Deploys orchestrator with database
    /// - Creates runner machines in specified regions
    /// - Registers all machines automatically
    ///
    /// Example:
    ///   fly-bench pool setup \
    ///     --name my-pool \
    ///     --regions iad,fra,nrt \
    ///     --runners-per-region 2 \
    ///     --org personal
    Setup {
        /// Name for the pool (Fly app name)
        #[arg(long)]
        name: String,

        /// Comma-separated list of regions (e.g., "iad,fra,nrt")
        #[arg(long, value_delimiter = ',')]
        regions: Vec<String>,

        /// Number of runner machines per region
        #[arg(long, default_value = "2")]
        runners_per_region: usize,

        /// Fly organization slug
        #[arg(long, default_value = "personal")]
        org: String,

        /// Docker image to use (default: latest published image)
        #[arg(long)]
        image: Option<String>,

        /// Orchestrator region
        #[arg(long, default_value = "iad")]
        orchestrator_region: String,
    },

    /// Create a new machine pool
    ///
    /// Creates a Fly.io app and provisions machines according to the pool
    /// configuration. Machines are created in a stopped state and can be
    /// started on demand.
    Create {
        /// Path to pool configuration YAML
        #[arg(short, long)]
        config: PathBuf,

        /// Custom runner image (default: uses published fly-bench runner)
        #[arg(long)]
        image: Option<String>,
    },

    /// List machines in a pool and their status
    ///
    /// Shows all machines in the pool, their Fly.io state, and any
    /// currently running processes on each machine.
    List {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: Option<String>,

        /// Path to pool configuration YAML (alternative to --app)
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Output format (table, json)
        #[arg(long, default_value = "table")]
        format: OutputFormat,
    },

    /// Destroy an entire pool
    ///
    /// Deletes all machines, volumes, and removes both Fly.io apps.
    /// This includes the orchestrator app ({app}-orchestrator) and runner app ({app}).
    /// Checks for active runs and requests confirmation before deletion.
    /// This action cannot be undone.
    ///
    /// Example:
    ///   fly-bench pool destroy --app fly-bench-pool
    ///   fly-bench pool destroy --app fly-bench-pool --force
    Destroy {
        /// Fly.io app name for the pool (base name, not including -orchestrator)
        #[arg(short, long)]
        app: Option<String>,

        /// Path to pool configuration YAML (alternative to --app)
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Force destruction without confirmation and ignore errors
        #[arg(long, default_value = "false")]
        force: bool,
    },

    /// Start specific machines in a pool
    Start {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Machine names to start
        #[arg(required = true)]
        machines: Vec<String>,
    },

    /// Stop specific machines in a pool
    Stop {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Machine names to stop
        #[arg(required = true)]
        machines: Vec<String>,
    },

    /// Show pool status including active runs, leases, and machines
    ///
    /// Displays current state of the pool including:
    /// - Total machines and their availability
    /// - Active benchmark runs
    /// - Active leases with expiration times
    Status {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,
    },

    /// Run a benchmark using pool machines
    ///
    /// Deploy a binary to server machine(s), run workloads from client machines,
    /// and collect metrics. The orchestrator allocates machines via the lease system.
    ///
    /// Example:
    ///   fly-bench pool run \
    ///     --app my-pool \
    ///     --server-regions iad \
    ///     --client-regions fra,nrt \
    ///     --server-binary ./target/release/my-server \
    ///     --server-port 8080 \
    ///     --workload workload.yaml
    Run {
        /// Fly.io app name for the pool
        #[arg(short, long)]
        app: String,

        /// Comma-separated list of regions for server machines (e.g., "iad" or "iad,fra")
        #[arg(long, value_delimiter = ',')]
        server_regions: Vec<String>,

        /// Comma-separated list of regions for client machines (e.g., "fra,nrt,syd")
        /// If not specified, uses the same regions as server
        #[arg(long, value_delimiter = ',')]
        client_regions: Option<Vec<String>>,

        /// Path to the server binary to deploy
        #[arg(long)]
        server_binary: PathBuf,

        /// Port the server binary listens on
        #[arg(long, default_value = "8080")]
        server_port: u16,

        /// Environment variables for the server (can be repeated)
        /// Format: KEY=VALUE
        #[arg(long = "server-env", value_parser = parse_env_var)]
        server_env: Vec<(String, String)>,

        /// Arguments to pass to the server binary
        #[arg(long = "server-args")]
        server_args: Option<String>,

        /// Health check path for the server (e.g., "/health")
        #[arg(long)]
        server_health_path: Option<String>,

        /// Path to workload configuration YAML
        #[arg(short, long)]
        workload: PathBuf,

        /// Output file for results JSON (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

/// Parse an environment variable in KEY=VALUE format.
fn parse_env_var(s: &str) -> Result<(String, String), String> {
    let parts: Vec<&str> = s.splitn(2, '=').collect();
    if parts.len() != 2 {
        return Err(format!("Invalid environment variable format: {}. Use KEY=VALUE", s));
    }
    Ok((parts[0].to_string(), parts[1].to_string()))
}

/// Parse a matrix variable in name=val1,val2,val3 format.
fn parse_matrix_variable(s: &str) -> Result<(String, Vec<String>), String> {
    let parts: Vec<&str> = s.splitn(2, '=').collect();
    if parts.len() != 2 {
        return Err(format!(
            "Invalid variable format: {}. Use name=val1,val2,val3",
            s
        ));
    }
    let name = parts[0].to_string();
    let values: Vec<String> = parts[1].split(',').map(|v| v.trim().to_string()).collect();
    if values.is_empty() {
        return Err(format!("Variable '{}' must have at least one value", name));
    }
    Ok((name, values))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum OutputFormat {
    #[default]
    Table,
    Json,
}

impl std::str::FromStr for OutputFormat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "table" => Ok(OutputFormat::Table),
            "json" => Ok(OutputFormat::Json),
            _ => Err(format!("Invalid format: {}. Use 'table' or 'json'", s)),
        }
    }
}

/// Metric to optimize for when comparing matrix results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum OptimizeMetric {
    /// Optimize for lowest p50 (median) latency
    P50,
    /// Optimize for lowest p99 latency (default)
    #[default]
    P99,
    /// Optimize for highest throughput (requests per second)
    Throughput,
    /// Optimize for lowest mean latency
    Mean,
}

/// Output format for comparison results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum CompareFormat {
    /// ASCII table output (default)
    #[default]
    Table,
    /// JSON output
    Json,
    /// Markdown table output
    Markdown,
}
