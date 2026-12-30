mod config;
mod configurator;
mod platform;
mod qr;
mod server;
mod setup;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "phone-deck",
    version,
    about = "Turn an Android phone into a locked-kiosk Stream Deck and live PC monitor"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the Phone Deck HTTP server (port 8765)
    Serve {
        /// Suppress QR code and banner output
        #[arg(long)]
        quiet: bool,
        /// Optional directory containing override index.html / config.html
        #[arg(long)]
        ui_dir: Option<PathBuf>,
    },
    /// Launch the Phone Deck Config desktop app (port 8766)
    Config {
        /// Print URL and run without opening a browser window
        #[arg(long)]
        no_browser: bool,
        /// Optional directory containing override index.html / config.html
        #[arg(long)]
        ui_dir: Option<PathBuf>,
    },
    /// Install host service + Config app on PC and inject the kiosk APK onto an Android phone
    Setup {
        /// Only install PC host service and Config app (skip ADB phone injection)
        #[arg(long)]
        pc_only: bool,
        /// Only inject/update the Android phone (skip PC service/shortcut setup)
        #[arg(long)]
        phone_only: bool,
        /// Install Config app without registering/starting the background host service
        #[arg(long)]
        no_autostart: bool,
        /// Reboot the phone after provisioning
        #[arg(long)]
        reboot: bool,
    },
    /// Alias for `setup --phone-only`: strictly check & inject the kiosk APK onto a connected phone
    Inject {
        /// Reboot the phone after injection
        #[arg(long)]
        reboot: bool,
    },
    /// Install only the PC hosting service and Phone Deck Config desktop shortcut
    InstallPc {
        #[arg(long)]
        no_autostart: bool,
    },
    /// Show installation, server, and ADB status
    Status,
    /// Remove the PC background service and Phone Deck Config shortcuts
    Uninstall {
        /// Also delete buttons.json and pairing token in the data directory
        #[arg(long)]
        purge: bool,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let cmd = cli.command.unwrap_or(Cmd::Serve {
        quiet: false,
        ui_dir: None,
    });

    let res = match cmd {
        Cmd::Serve { quiet, ui_dir } => server::run_server(quiet, ui_dir).await,
        Cmd::Config { no_browser, ui_dir } => configurator::run_configurator(no_browser, ui_dir).await,
        Cmd::Setup {
            pc_only,
            phone_only,
            no_autostart,
            reboot,
        } => setup::run_setup(pc_only, phone_only, no_autostart, reboot),
        Cmd::Inject { reboot } => setup::run_setup(false, true, false, reboot),
        Cmd::InstallPc { no_autostart } => setup::install_pc(no_autostart).map(|_| ()),
        Cmd::Status => setup::run_status(),
        Cmd::Uninstall { purge } => setup::run_uninstall(purge),
    };

    if let Err(err) = res {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }
}
