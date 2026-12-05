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
    /// Print every setting with its default value.
    DefaultConfig,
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
        Cmd::DefaultConfig => {
            print!("{}", config::Config::default_toml());
            Ok(())
        }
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
    route_signals();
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
    let mut app = ui::run(app::ShellApp::new(cfg, hypr)).map_err(|e| anyhow::anyhow!("{e}"))?;
    app.shutdown();
    Ok(())
}

/// SIGTERM/SIGINT/SIGHUP become `msg quit`, so the loop ends normally and state is saved.
/// Must run before any thread exists: the blocked mask is inherited by every later thread.
fn route_signals() {
    // SAFETY: plain libc signal-mask calls on a zeroed, then initialised, sigset_t.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        let set = set;
        std::thread::Builder::new()
            .name("signals".into())
            .spawn(move || {
                let mut sig = 0;
                if libc::sigwait(&set, &mut sig) == 0 {
                    log::info!("signal {sig}: quitting");
                    if control::send("quit").is_err() {
                        std::process::exit(0);
                    }
                }
            })
            .expect("spawn signal thread");
    }
}
