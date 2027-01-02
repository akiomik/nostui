//! A D-Bus session bus of a test's own, and a media player on it.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{self, Child, Command, Stdio};
use std::time::Duration;

use nostui::Result;
use tokio::time;
use zbus::connection::{self, Connection};
use zbus::zvariant::Value;

/// How often the player repeats what it is playing. A signal sent before nostui listens
/// is lost, and nothing outside nostui can see when it starts to.
const REPEAT: Duration = Duration::from_millis(200);

/// Where a bus is going to be. Nothing listens there until [`Self::start`].
pub struct SessionBus {
    socket: PathBuf,
    daemon: Option<Child>,
}

impl SessionBus {
    /// `name` keeps the buses of tests that run side by side apart.
    pub fn not_started(name: &str) -> Self {
        // Not in the target directory: a socket's path has to fit in 108 bytes.
        let socket = env::temp_dir().join(format!("nostui-{}-{name}", process::id()));

        Self {
            socket,
            daemon: None,
        }
    }

    pub fn address(&self) -> String {
        format!("unix:path={}", self.socket.display())
    }

    /// Start the bus, and return once it accepts connections.
    pub fn start(&mut self) -> Result<()> {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .arg(format!("--address={}", self.address()))
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = daemon.stdout.take();
        self.daemon = Some(daemon);

        // It prints its address once it listens on it.
        if let Some(stdout) = stdout {
            BufReader::new(stdout).read_line(&mut String::new())?;
        }

        Ok(())
    }

    /// Be a player that is playing `title` by `artist`, for as long as this is polled.
    pub async fn play(&self, title: &str, artist: &str) -> Result<()> {
        let address = self.address();
        let player: Connection = connection::Builder::address(address.as_str())?
            .name("org.mpris.MediaPlayer2.nostui_test")?
            .build()
            .await?;

        loop {
            let track = HashMap::from([
                ("xesam:title", Value::from(title)),
                ("xesam:artist", Value::from(vec![artist])),
                ("mpris:length", Value::from(180_000_000_i64)),
            ]);
            let changed = HashMap::from([("Metadata", Value::from(track))]);
            player
                .emit_signal(
                    None::<&str>,
                    "/org/mpris/MediaPlayer2",
                    "org.freedesktop.DBus.Properties",
                    "PropertiesChanged",
                    &("org.mpris.MediaPlayer2.Player", changed, Vec::<&str>::new()),
                )
                .await?;
            time::sleep(REPEAT).await;
        }
    }
}

impl Drop for SessionBus {
    fn drop(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
        let _ = fs::remove_file(&self.socket);
    }
}
