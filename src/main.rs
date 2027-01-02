#![deny(warnings)]

use clap::Parser;
use color_eyre::eyre::Result;
use nostr_sdk::prelude::*;
use tears::Runtime;

use nostui::{
    application::config::{Config, Identity},
    infrastructure::cli::Cli,
    runtime::{InitFlags, TearsApp},
    utils::{initialize_logging, initialize_panic_handler},
};

/// Take over the terminal, run the application on it, and restore it on every path out —
/// including a failure to clear it, which used to leave the caller on the alternate
/// screen in raw mode.
async fn run_on_terminal(init_flags: InitFlags) -> Result<()> {
    let mut terminal = ratatui::init();

    let result = async {
        terminal.clear()?;
        log::info!("Starting Tears application");
        Runtime::<TearsApp>::new(init_flags)
            .run(&mut terminal)
            .await
    }
    .await;

    ratatui::restore();

    Ok(result?)
}

async fn tokio_main() -> Result<()> {
    // First: an error made before it would be reported without it, and keep it out.
    initialize_panic_handler()?;
    // Held until the configuration has been read. On a first run where both live in one
    // directory, what to put there is what somebody needs to hear first.
    let logging = initialize_logging();

    // Parsed for `--help`, `--version`, and to reject anything else; nostui takes no
    // options of its own since #527 removed `--tick-rate`. It binds nothing and returns
    // a value with no fields, so deleting it looks like tidying — `tests/cli.rs` runs
    // the binary to make that a failing test rather than a silent change of behaviour.
    let _ = <Cli as Parser>::parse();

    // Load configuration
    let (config, identity) = Config::new()?;
    logging?;

    // Create Nostr client
    // The monitor is how `NostrEvents` hears of a relay that is reached or lost. Falling
    // behind is no loss: it then looks at the relays themselves.
    let client = Client::builder().monitor(Monitor::new(256)).build();
    let (pubkey, keys) = match identity {
        Identity::ReadOnly(pubkey) => (pubkey, None),
        Identity::Signer(keys) => (keys.public_key(), Some(keys)),
    };
    log::info!("Starting nostui with public key: {pubkey}");

    // Add relays from config
    for relay_url in &config.relays {
        log::info!("Adding relay: {relay_url}");
        client.add_relay(relay_url).await?;
    }

    // Connect to relays
    log::info!("Connecting to relays...");
    client.connect().await;

    // Create initialization flags for TearsApp
    let init_flags = InitFlags {
        pubkey,
        keys,
        config,
        nostr_client: client,
    };

    run_on_terminal(init_flags).await
}

#[tokio::main]
async fn main() -> Result<()> {
    if let Err(e) = tokio_main().await {
        eprintln!("{} error: Something went wrong", env!("CARGO_PKG_NAME"));
        Err(e)
    } else {
        Ok(())
    }
}
