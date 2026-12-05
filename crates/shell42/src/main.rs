mod app;
mod bar;
mod notifications;
mod osd;
mod overview;
mod popup;
mod rearrange;
mod switcher;
mod tooltip;
mod control;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "shell42", version, about = "Hyprland desktop shell")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the shell (default).
    Daemon,
    /// Send a command to the running shell, e.g. `shell42 msg reload`.
    Msg {
        #[arg(required = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn")).init();
    match Cli::parse().cmd.unwrap_or(Cmd::Daemon) {
        Cmd::Daemon => daemon(),
        Cmd::Msg { args } => {
            let reply = control::send(&args.join(" "))?;
            if !reply.is_empty() {
                println!("{reply}");
            }
            if reply.starts_with("error") {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

fn daemon() -> anyhow::Result<()> {
    if control::send("ping").is_ok() {
        anyhow::bail!("shell42 is already running");
    }
    match config::migrate::panel_settings(&config::config_dir()) {
        Ok(true) => log::info!("imported hidden bar items from panel-settings.json"),
        Ok(false) => {}
        Err(e) => log::warn!("panel-settings.json import: {e}"),
    }
    let path = config::config_path();
    let cfg = config::Config::load(&path).unwrap_or_else(|e| {
        log::error!("{e}; using defaults");
        config::Config::default()
    });
    let hypr = hypr::Hypr::from_env()?;
    ui::run(app::ShellApp::new(cfg, hypr)).map_err(|e| anyhow::anyhow!("{e}"))
}
