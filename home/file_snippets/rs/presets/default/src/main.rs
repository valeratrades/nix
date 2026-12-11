use std::{sync::Arc, time::Duration};

use clap::Parser;
pub mod config;
use config::{LiveSettings, SettingsFlags};

fn main() {
    v_utils::clientside!();
    let cli = Cli::parse();
    let live_settings = Arc::new(v_utils::utils::exit_on_error(LiveSettings::new(cli.settings, Duration::from_secs(5))));
    greet(live_settings);
}

#[derive(Parser, Default)]
#[command(author, version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GIT_HASH"), ")"), about, long_about = None)]
struct Cli {
    #[command(flatten)]
    settings: SettingsFlags,
}

fn greet(settings: Arc<LiveSettings>) {
    let config = settings.config();
    println!("Hello, {}!", config.unwrap().example_greet);
}
