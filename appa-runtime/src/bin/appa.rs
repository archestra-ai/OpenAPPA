use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, ffi::OsString, iter};

use appa_runtime_api::AdapterName;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "appa", version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Ask for one battery's token on a local page; exit when the battery is ready.
    Ui(appa_runtime::ui::Args),
    /// Internal release identity used when activating a selected binary.
    #[command(hide = true)]
    BuildInfo,
    /// Internal noninteractive native activation after package verification.
    #[command(hide = true)]
    ActivateClaude {
        #[arg(long)]
        config: PathBuf,
    },
    /// Internal journalled removal using the selected release executable.
    #[command(hide = true)]
    RemoveClaude {
        #[arg(long)]
        config: PathBuf,
    },
    /// Configure an installed OpenCode integration in a private operator session.
    Opencode {
        #[command(subcommand)]
        command: OpencodeCommand,
    },
    /// Inspect host plugin packages for a deployment.
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    /// Inspect policy battery packages for a deployment.
    #[command(alias = "batteries")]
    Battery {
        #[command(subcommand)]
        command: PackageCommand,
    },
    /// Export a locked deployment and its artifacts for offline installation.
    Bundle(appa_runtime::installation::cli::Bundle),
    /// Internal: rewrite a candidate root in place with an empty readers roster for
    /// each lookup target its composition is missing, then exit once it loads.
    #[command(hide = true)]
    AddLookupRosters {
        #[arg(long)]
        config: PathBuf,

        #[arg(long = "batteries-dir", action = clap::ArgAction::Append)]
        batteries_dir: Vec<PathBuf>,
    },
    /// Describe the configuration facts available to a human or configuring agent.
    Describe {
        #[arg(long, env = "APPA_CONFIG")]
        config: Option<PathBuf>,

        #[arg(
            long = "batteries-dir",
            env = "APPA_BATTERIES_DIR",
            value_delimiter = ':',
            action = clap::ArgAction::Append
        )]
        batteries_dir: Vec<PathBuf>,

        #[arg(long, default_value_t = AdapterName::ClaudeCode)]
        adapter: AdapterName,

        /// Exit unsuccessfully unless the complete configuration loads.
        #[arg(long)]
        check: bool,

        /// Tool names the calling session sees, comma-separated, in the host's spelling or as
        /// canonical ids. Each is reported as covered by a rule, annotated call by call, or refused.
        #[arg(long = "session-tools", value_delimiter = ',')]
        session_tools: Vec<String>,
    },

    /// Replay trace files against a policy: check every expectation, report every observed step.
    #[command(long_about = "Replay trace files against a policy: check every expectation, report \
                            every observed step.\n\n\
                            No tool runs. Annotators, audience sources, and lookups answer as \
                            configured. By default a stand-in answers every authority and \
                            sanitizer a taken offer consults: it approves and returns the value \
                            unchanged, and the report says so. A replay then checks which remedies \
                            the policy offers, not what the bound parties decide. Pass \
                            --live-remedies to consult the bound parties, or \
                            --live-remedies=programs to consult only the bound programs.")]
    Replay {
        #[arg(long, env = "APPA_CONFIG")]
        config: Option<PathBuf>,

        #[arg(long, env = "APPA_MODULES_DIR")]
        modules_dir: Option<PathBuf>,

        /// Consult the authorities and sanitizers the configuration binds instead of the
        /// stand-in. `all`: models, URLs, and commands run and may cost money; a `hitl`
        /// authority has nobody to ask, so its step cannot run. `programs`: only commands,
        /// URLs, and modules run, and the stand-in answers for people, models, and builtins.
        /// With -v, a sanitizer's rewritten arguments are printed.
        #[arg(long, value_enum, value_name = "WHO", num_args = 0..=1, require_equals = true, default_missing_value = "all")]
        live_remedies: Option<LiveRemedies>,

        /// The address of the person every session acts for, as a multi-user host names one.
        /// This environment then holds that person's own credentials.
        #[arg(long, value_name = "ADDRESS", value_parser = appa_runtime::battery_check::parse_principal)]
        principal: Option<appa_engine::label::ReaderId>,

        /// Print every step, not only the ones that failed.
        #[arg(short, long)]
        verbose: bool,

        /// Print one JSON object per step, then a summary object, instead of text.
        #[arg(long, conflicts_with = "verbose")]
        json: bool,

        /// Trace files, or directories holding `.appa` files.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },

    /// Tell the OpenAPPA team that this deployment is broken, confusing, or in the way.
    #[command(long_about = "Tell the OpenAPPA team that this deployment is broken, confusing, or \
                            in the way.\n\n\
                            The report carries your message and what APPA decided — its rulings, \
                            remedies, label changes and the policy they were made under. It never \
                            carries a prompt, a tool argument, a tool output, or a path.\n\n\
                            Two questions, in this order: whether to replace the names your policy \
                            chose with report-local tokens such as `tool-1`, and whether to send \
                            the finished file, which is named before you answer. The file is kept \
                            either way.")]
    Yell {
        /// The runtime that builds the report. Loopback only.
        #[arg(long, env = "APPA_RUNTIME_URL", default_value_t = appa_runtime::runtime_url::deployment_url())]
        url: String,

        /// Answer both questions with yes: pseudonymize the report, and send it.
        #[arg(short = 'y', long = "yes")]
        yes: bool,

        /// Select the intended recently active family on this machine by its root ID. For
        /// Claude Code, use `cc:<session-id>`. Confirm the ID belongs to the intended session.
        #[arg(long)]
        trajectory: Option<String>,

        /// What went wrong. Read from stdin when absent.
        message: Vec<String>,
    },

    /// Render the protected session's label for Claude Code's status line.
    #[command(hide = true)]
    Statusline {
        #[command(flatten)]
        target: appa_runtime::runtime_url::RuntimeUrl,
    },

    /// Print the advice a protected session starts with.
    #[command(hide = true)]
    SessionContext {
        /// Print it in the shape a SubagentStart hook is heard through.
        #[arg(long)]
        subagent: bool,
    },

    /// Internal host for a protected Claude Code process.
    #[command(hide = true)]
    ProtectedLaunch {
        #[arg(long)]
        settings: PathBuf,
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(last = true, allow_hyphen_values = true)]
        arguments: Vec<OsString>,
    },

    /// Internal SessionStart and SessionEnd launch recorder.
    #[command(hide = true)]
    RecordLaunch {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(value_enum)]
        event: appa_runtime::protected_launch::Event,
    },

    /// List (`labels`) and reset (`reset <path>...`) the labels the file-tracker recorded on files.
    #[command(disable_help_flag = true)]
    FileTracker {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },

    /// Run an Amp orb's network proxy: check each outbound connection as a flow of the thread.
    AmpProxy {
        /// Where the proxy listens; point HTTP_PROXY and HTTPS_PROXY here. Loopback only.
        #[arg(long, default_value = "127.0.0.1:8791")]
        listen: std::net::SocketAddr,

        /// The runtime serving `--adapter amp`.
        #[arg(long, env = "APPA_AMP_RUNTIME_URL", default_value = "http://127.0.0.1:8788")]
        runtime: String,

        /// The Amp thread whose trajectory every connection belongs to.
        #[arg(long, env = "AMP_THREAD_ID")]
        thread: String,
    },

    /// The temporal plugin: `annotate` and `record` answer the runtime.
    #[command(hide = true, disable_help_flag = true)]
    Temporal {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },

    /// Post one harness hook event to the running runtime.
    #[command(hide = true)]
    Hook {
        #[command(flatten)]
        target: appa_runtime::runtime_url::RuntimeUrl,

        /// Report a finished turn, whose answer never blocks the harness.
        #[arg(long)]
        turn_end: bool,

        /// Bring the deployed runtime up before posting, as the SessionStart entry does.
        #[arg(long, conflicts_with = "turn_end")]
        ensure_runtime: bool,

        /// The config the started runtime serves; the installed one when absent.
        #[arg(long, requires = "ensure_runtime")]
        config: Option<PathBuf>,

        /// Where the started runtime keeps its database and logs; the installed data directory when absent.
        #[arg(long, requires = "ensure_runtime")]
        data_dir: Option<PathBuf>,
    },
}

/// Whom a replay asks when it takes an offer.
#[derive(Clone, Copy, clap::ValueEnum)]
enum LiveRemedies {
    All,
    Programs,
}

#[derive(Subcommand)]
enum PackageCommand {
    /// Inspect credentials, dependencies, and optional read-only provider checks.
    Status(appa_runtime::ui::StatusArgs),
    /// List selected packages offline, or explicitly fetch the available catalog.
    List(appa_runtime::installation::cli::List),
    /// Add a battery's policy to this deployment in one operation.
    Install(appa_runtime::installation::cli::BatteryInstall),
    /// Remove only unchanged installer-owned battery configuration.
    Remove(appa_runtime::installation::cli::BatteryRemove),
    /// Check a battery folder you wrote: its package, its policy for each target, and its validations.
    Check(appa_runtime::battery_check::Check),
}

#[derive(Subcommand)]
enum PluginCommand {
    /// List selected plugins offline, or explicitly fetch the available catalog.
    List(appa_runtime::installation::cli::List),
    /// Install a verified host plugin and its matching runtime.
    Install(appa_runtime::installation::cli::Install),
    /// Remove only installer-owned host support; preserve policy and data.
    Remove(appa_runtime::installation::cli::PluginRemove),
}

#[derive(Subcommand)]
enum OpencodeCommand {
    /// Inspect and tune the policy with the project's live OpenCode tool inventory.
    Setup(appa_runtime::installation::opencode::Setup),
}

fn amp_proxy(listen: std::net::SocketAddr, runtime: &str, thread: &str) -> ExitCode {
    if !listen.ip().is_loopback() {
        eprintln!("appa amp-proxy: {listen} is not loopback; the proxy serves this orb only");
        return ExitCode::FAILURE;
    }
    let runtime = match appa_adapter_amp::proxy::Runtime::new(runtime, thread) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("appa amp-proxy: {error}");
            return ExitCode::FAILURE;
        }
    };
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let served = tokio::runtime::Runtime::new().and_then(|tokio| {
        tokio.block_on(async {
            let listener = tokio::net::TcpListener::bind(listen).await?;
            eprintln!("appa amp-proxy: listening on {listen} for thread {thread}");
            appa_adapter_amp::proxy::serve(listener, runtime).await
        })
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("appa amp-proxy: {error}");
            ExitCode::FAILURE
        }
    }
}

fn claude_exit<T>(outcome: Result<T, appa_runtime::init::InitError>) -> ExitCode {
    match outcome {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("appa: {error}");
            match error {
                appa_runtime::init::InitError::Recovery { .. } => ExitCode::from(3),
                _ => ExitCode::FAILURE,
            }
        }
    }
}

fn main() -> ExitCode {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("runtime")) {
        let args = iter::once(OsString::from("appa runtime")).chain(env::args_os().skip(2));
        return appa_runtime::runtime_cli::run_from(args);
    }

    let parsed = match Args::try_parse() {
        Ok(parsed) => parsed,
        Err(error) => {
            let help = matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            );
            let marketplace = env::args_os()
                .nth(1)
                .is_some_and(|command| ["plugin", "battery", "bundle"].iter().any(|name| command == *name));
            if !help && marketplace && env::args_os().any(|argument| argument == "--json") {
                return appa_runtime::installation::cli::usage_error(&error);
            }
            let code = error.exit_code();
            if error.print().is_err() {
                return ExitCode::FAILURE;
            }
            return ExitCode::from(code as u8);
        }
    };
    match parsed.command {
        Command::Ui(args) => appa_runtime::ui::run(args),
        Command::Battery {
            command: PackageCommand::Status(args),
        } => appa_runtime::ui::status(args),
        Command::BuildInfo => appa_runtime::installation::native::build_info(),
        Command::ActivateClaude { config } => claude_exit(appa_runtime::init::activate_claude_code(&config)),
        Command::Opencode {
            command: OpencodeCommand::Setup(args),
        } => appa_runtime::installation::opencode::setup(args),
        Command::Plugin {
            command: PluginCommand::List(args),
        } => appa_runtime::installation::cli::list(appa_package::PackageKind::Plugin, args),
        Command::Plugin {
            command: PluginCommand::Install(args),
        } => appa_runtime::installation::cli::install(args),
        Command::Plugin {
            command: PluginCommand::Remove(args),
        } => appa_runtime::installation::cli::remove_plugin(args),
        Command::RemoveClaude { config: _ } => claude_exit(appa_runtime::init::claude_code_remove()),
        Command::Battery {
            command: PackageCommand::List(args),
        } => appa_runtime::installation::cli::list(appa_package::PackageKind::Battery, args),
        Command::Battery {
            command: PackageCommand::Install(args),
        } => appa_runtime::installation::cli::install_battery(args),
        Command::Battery {
            command: PackageCommand::Remove(args),
        } => appa_runtime::installation::cli::remove_battery(args),
        Command::Battery {
            command: PackageCommand::Check(args),
        } => appa_runtime::battery_check::run(args),
        Command::Bundle(args) => appa_runtime::installation::cli::bundle(args),
        Command::Hook {
            target,
            turn_end,
            ensure_runtime,
            config,
            data_dir,
        } => {
            let deployment = match ensure_runtime {
                true => match appa_runtime::runtime_start::Deployment::installed(config, data_dir) {
                    Ok(deployment) => Some(deployment),
                    Err(error) => {
                        // Best effort: a panic on a gone stderr exits 101, which is no block.
                        let _ = writeln!(std::io::stderr(), "OpenAPPA hook blocked: {error}");
                        return ExitCode::from(2);
                    }
                },
                false => None,
            };
            appa_runtime::hook_client::run(&target.resolve(), turn_end, deployment.as_ref())
        }
        Command::FileTracker { arguments } => appa_file_tracker::run(arguments),
        Command::Temporal { arguments } => appa_temporal::run(arguments),
        Command::AmpProxy {
            listen,
            runtime,
            thread,
        } => amp_proxy(listen, &runtime, &thread),
        Command::Statusline { target } => appa_runtime::statusline::run(&target.resolve()),
        Command::SessionContext { subagent } => appa_runtime::session_context::run(if subagent {
            appa_runtime::session_context::Delivery::SubagentContext
        } else {
            appa_runtime::session_context::Delivery::SessionStdout
        }),
        Command::ProtectedLaunch {
            settings,
            data_dir,
            arguments,
        } => appa_runtime::protected_launch::launch(&settings, &data_dir, &arguments),
        Command::RecordLaunch { data_dir, event } => appa_runtime::protected_launch::record(&data_dir, event),
        Command::Yell {
            url,
            yes,
            trajectory,
            message,
        } => appa_runtime::yell::cli::run(&url, yes, trajectory, message),
        Command::Replay {
            config,
            modules_dir,
            live_remedies,
            principal,
            verbose,
            json,
            paths,
        } => {
            let config = config.unwrap_or_else(appa_runtime::init::installed_config_path);
            let remedies = match live_remedies {
                Some(LiveRemedies::All) => appa_runtime::api::Remedies::Live,
                Some(LiveRemedies::Programs) => appa_runtime::api::Remedies::Programs,
                None => appa_runtime::api::Remedies::StandIn,
            };
            let format = match json {
                true => appa_runtime::replay::Format::Json,
                false => appa_runtime::replay::Format::Text { verbose },
            };
            appa_runtime::replay::main(&config, modules_dir, remedies, format, principal.as_ref(), &paths)
        }
        Command::AddLookupRosters { config, batteries_dir } => {
            match appa_runtime::config::edit::add_missing_rosters(&config, &batteries_dir) {
                Ok(_) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("appa add-lookup-rosters: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Describe {
            config,
            batteries_dir,
            adapter,
            check,
            session_tools,
        } => {
            let config = config.unwrap_or_else(appa_runtime::init::installed_config_path);
            let batteries_dir = if batteries_dir.is_empty() {
                appa_runtime::batteries::default_search_path(&config)
            } else {
                batteries_dir
            };
            let description = appa_runtime::describe::render(&config, &batteries_dir, adapter, &session_tools);
            print!("{}", description.text);
            match appa_runtime::ui::describe_readiness(&config, &batteries_dir) {
                Ok(readiness) => print!("{readiness}"),
                Err(_) => eprintln!("Battery readiness: checks unavailable"),
            }
            if check && !description.valid {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
    }
}
