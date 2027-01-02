//! What `tests/terminal.rs` stands on: nostui on a pseudo-terminal, and a relay with
//! something on it. On Linux also a session bus, and a media player on it.

#[cfg(target_os = "linux")]
pub mod session_bus;

use std::collections::BTreeSet;
use std::fs;
use std::future::Future;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nostr_sdk::prelude::*;
use nostui::Result;
use portable_pty::{native_pty_system, Child, CommandBuilder, ExitStatus, MasterPty, PtySize};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::{sleep, timeout};

/// Reached only by a failure, so generous: what it bounds is how long a broken build
/// takes to say so.
const DEADLINE: Duration = Duration::from_secs(30);

/// How often a condition is looked at again. Not a wait for anything: a screen that is
/// already right is seen at once.
const POLL: Duration = Duration::from_millis(10);

/// How long a key that is pressed repeatedly is given to show its effect before it is
/// pressed again. Too short costs a redundant key press, not a failure.
const REPEAT: Duration = Duration::from_millis(300);

const ROWS: NonZeroU16 = NonZeroU16::new(40).expect("not zero");
const COLS: NonZeroU16 = NonZeroU16::new(100).expect("not zero");

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

/// A lock a panicking thread poisoned is still worth reading: the screen is what the
/// failure message is made of.
fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The half of a terminal that answers. nostui asks where the cursor is before it draws
/// anything and gives up starting when nothing replies.
struct Replies {
    writer: Writer,
}

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        _: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if c == 'n' && params == [[6]] {
            let (row, col) = screen.cursor_position();
            let _ = write!(lock(&self.writer), "\x1b[{};{}R", row + 1, col + 1);
        }
    }
}

/// A running nostui, and the terminal it is running on.
pub struct Nostui {
    child: Box<dyn Child + Send + Sync>,
    terminal: Arc<Mutex<vt100::Parser<Replies>>>,
    master: Box<dyn MasterPty + Send>,
    writer: Writer,
    reader: Option<JoinHandle<()>>,
    directory: PathBuf,
}

impl Nostui {
    /// Start the built binary with `config` as its `config.json`.
    pub fn start(config: &str) -> Result<Self> {
        Self::start_with_env(config, &[])
    }

    /// [`Self::start`], with these added to its environment.
    pub fn start_with_env(config: &str, env: &[(&str, &str)]) -> Result<Self> {
        // A directory per run, since the log is truncated at every start and the tests
        // in this binary run side by side.
        static RUN: AtomicUsize = AtomicUsize::new(0);
        let run = RUN.fetch_add(1, Ordering::Relaxed);
        let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("terminal-{run}"));
        // The last run of the tests left its log here, and a wait for a line would find
        // the old one until nostui gets as far as truncating it.
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory)?;
        fs::write(directory.join("config.json"), config)?;

        let pty = native_pty_system()
            .openpty(PtySize {
                rows: ROWS.get(),
                cols: COLS.get(),
                ..PtySize::default()
            })
            .map_err(|e| color_eyre::eyre::eyre!(e))?;

        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_nostui"));
        command.env("TERM", "xterm-256color");
        command.env("NOSTUI_CONFIG", &directory);
        command.env("NOSTUI_DATA", &directory);
        command.env("RUST_LOG", "nostui=info");
        // CI asks for backtraces, and one is taller than the screen: it scrolls the
        // error it belongs to out of sight.
        command.env("RUST_BACKTRACE", "0");
        command.env_remove("RUST_LIB_BACKTRACE");
        for (name, value) in env {
            command.env(name, value);
        }
        let child = pty
            .slave
            .spawn_command(command)
            .map_err(|e| color_eyre::eyre::eyre!(e))?;
        // The child's copies are the only ones left, so the reader below sees the end
        // when nostui does.
        drop(pty.slave);

        let writer: Writer = Arc::new(Mutex::new(
            pty.master
                .take_writer()
                .map_err(|e| color_eyre::eyre::eyre!(e))?,
        ));
        let terminal = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
            ROWS,
            COLS,
            0,
            Replies {
                writer: Arc::clone(&writer),
            },
        )));

        let mut output = pty
            .master
            .try_clone_reader()
            .map_err(|e| color_eyre::eyre::eyre!(e))?;
        let screen = Arc::clone(&terminal);
        let reader = thread::spawn(move || {
            let mut buffer = [0; 4096];
            // Linux reports the far end closing as an error and macOS as an empty read.
            while let Ok(read @ 1..) = output.read(&mut buffer) {
                lock(&screen).process(&buffer[..read]);
            }
        });

        Ok(Self {
            child,
            terminal,
            master: pty.master,
            writer,
            reader: Some(reader),
            directory,
        })
    }

    /// Send what a terminal would for these keys.
    pub fn press(&mut self, keys: &str) -> Result<()> {
        let mut writer = lock(&self.writer);
        writer.write_all(keys.as_bytes())?;
        writer.flush()?;

        Ok(())
    }

    /// Open the composer with `key` and type a draft into it, a step at a time.
    ///
    /// Each step waits for the last to be on the screen, as somebody at a keyboard does.
    /// Keys that arrive together are resolved together, so a draft sent along with the
    /// key that opens the composer is read as the key bindings it spells.
    pub fn draft(&mut self, key: &str, text: &str) -> Result<()> {
        self.press(key)?;
        self.wait_for_text("Press ESC to close");
        self.press(text)?;
        self.wait_for_text(text);

        Ok(())
    }

    /// Select the newest note, and wait for it to be drawn as selected.
    pub fn select_newest(&mut self) -> Result<()> {
        self.press("g")?;
        self.wait_for("a selected note", |_| self.highlights_something());

        Ok(())
    }

    /// Whether anything is drawn in reverse video, as the selected note's author is.
    fn highlights_something(&self) -> bool {
        let terminal = lock(&self.terminal);
        let screen = terminal.screen();
        let (rows, cols) = screen.size();

        (0..rows.get()).any(|row| {
            (0..cols.get()).any(|col| screen.cell(row, col).is_some_and(vt100::Cell::inverse))
        })
    }

    /// The text on the screen, one line per row.
    pub fn screen(&self) -> String {
        lock(&self.terminal).screen().contents()
    }

    /// Whether nostui has the terminal: it draws on the alternate screen and gives the
    /// main one back.
    pub fn holds_the_terminal(&self) -> bool {
        lock(&self.terminal).screen().alternate_screen()
    }

    pub fn wait_for_text(&self, text: &str) {
        self.wait_for(text, |screen| screen.contains(text));
    }

    pub fn wait_for(&self, what: &str, condition: impl Fn(&str) -> bool) {
        if !self.becomes(DEADLINE, &condition) {
            self.fail(what);
        }
    }

    /// Press `key` until `condition` holds, for a key whose effect depends on what has
    /// arrived from the relay by the time it is handled.
    pub fn press_until(
        &mut self,
        key: &str,
        what: &str,
        condition: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let started = Instant::now();
        while started.elapsed() < DEADLINE {
            self.press(key)?;
            if self.becomes(REPEAT, &condition) {
                return Ok(());
            }
        }
        self.fail(what)
    }

    fn becomes(&self, within: Duration, condition: &impl Fn(&str) -> bool) -> bool {
        let started = Instant::now();
        loop {
            if condition(&self.screen()) {
                return true;
            }
            if started.elapsed() >= within {
                return false;
            }
            thread::sleep(POLL);
        }
    }

    /// Wait for a line only the log has. For a step on the way to what a test is about:
    /// what nostui does is asserted on the screen.
    #[cfg(target_os = "linux")]
    pub fn wait_for_log(&self, text: &str) {
        if !self.becomes(DEADLINE, &|_| self.log().contains(text)) {
            self.fail(&format!("{text:?} in the log"));
        }
    }

    /// What nostui has logged so far.
    pub fn log(&self) -> String {
        fs::read_to_string(self.directory.join("nostui.log")).unwrap_or_default()
    }

    fn fail(&self, what: &str) -> ! {
        let log = self.log();
        panic!(
            "waited {DEADLINE:?} for {what}\n--- screen\n{}\n--- log\n{log}",
            self.screen()
        );
    }

    pub fn resize(&self, rows: NonZeroU16, cols: NonZeroU16) -> Result<()> {
        lock(&self.terminal).screen_mut().set_size(rows, cols);
        self.master
            .resize(PtySize {
                rows: rows.get(),
                cols: cols.get(),
                ..PtySize::default()
            })
            .map_err(|e| color_eyre::eyre::eyre!(e))
    }

    /// Send SIGINT from outside, as `kill -INT` does. Ctrl+C at a raw terminal is a byte.
    pub fn interrupt(&self) -> Result<()> {
        let pid = self
            .child
            .process_id()
            .and_then(|pid| libc::pid_t::try_from(pid).ok())
            .ok_or_else(|| color_eyre::eyre::eyre!("nostui has no process id"))?;
        // SAFETY: `kill` takes no pointers, and the child has not been waited for, so the
        // id is still its own.
        if unsafe { libc::kill(pid, libc::SIGINT) } != 0 {
            return Err(io::Error::last_os_error().into());
        }

        Ok(())
    }

    /// Wait for nostui to exit and for everything it wrote to reach the screen.
    pub fn wait_for_exit(&mut self) -> Result<ExitStatus> {
        let started = Instant::now();
        while started.elapsed() < DEADLINE {
            if let Some(status) = self.child.try_wait()? {
                if let Some(reader) = self.reader.take() {
                    let _ = reader.join();
                }
                return Ok(status);
            }
            thread::sleep(POLL);
        }
        self.fail("nostui to exit")
    }
}

impl Drop for Nostui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Refuses one author's text notes and takes everything else.
#[derive(Debug)]
struct RefuseNotesBy(PublicKey);

impl WritePolicy for RefuseNotesBy {
    fn admit_event<'a>(
        &'a self,
        event: &'a Event,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = WritePolicyResult> + Send + 'a>> {
        Box::pin(async move {
            if event.pubkey == self.0 && event.kind == Kind::TextNote {
                WritePolicyResult::reject(MachineReadablePrefix::Blocked, "refused on purpose")
            } else {
                WritePolicyResult::Accept
            }
        })
    }
}

/// Answers nothing about one author's text notes until it is let go, and then takes them.
#[derive(Debug)]
struct HoldNotesBy(PublicKey, Arc<Semaphore>);

impl WritePolicy for HoldNotesBy {
    fn admit_event<'a>(
        &'a self,
        event: &'a Event,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = WritePolicyResult> + Send + 'a>> {
        Box::pin(async move {
            if event.pubkey == self.0 && event.kind == Kind::TextNote {
                let _ = self.1.acquire().await;
            }
            WritePolicyResult::Accept
        })
    }
}

/// Refuses to answer any query.
#[derive(Debug)]
struct RefuseQueries;

impl QueryPolicy for RefuseQueries {
    fn admit_query<'a>(
        &'a self,
        _query: &'a mut Filter,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = QueryPolicyResult> + Send + 'a>> {
        Box::pin(async {
            QueryPolicyResult::reject(MachineReadablePrefix::Blocked, "refused on purpose")
        })
    }
}

/// Refuses the first text note of one author's and takes everything after it.
#[derive(Debug)]
struct RefuseFirstNoteBy(PublicKey, AtomicUsize);

impl WritePolicy for RefuseFirstNoteBy {
    fn admit_event<'a>(
        &'a self,
        event: &'a Event,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = WritePolicyResult> + Send + 'a>> {
        Box::pin(async move {
            if event.pubkey == self.0
                && event.kind == Kind::TextNote
                && self.1.fetch_add(1, Ordering::SeqCst) == 0
            {
                WritePolicyResult::reject(MachineReadablePrefix::Blocked, "refused on purpose")
            } else {
                WritePolicyResult::Accept
            }
        })
    }
}

/// A relay, and the account nostui signs in to it with.
pub struct World {
    pub me: Keys,
    relay: LocalRelay,
    client: Client,
    url: RelayUrl,
}

impl World {
    pub async fn new() -> Result<Self> {
        Self::on(Keys::generate(), LocalRelay::builder()).await
    }

    pub async fn refusing_notes_by_me() -> Result<Self> {
        let me = Keys::generate();
        let relay = LocalRelay::builder().write_policy(RefuseNotesBy(me.public_key()));
        Self::on(me, relay).await
    }

    pub async fn refusing_my_first_note() -> Result<Self> {
        let me = Keys::generate();
        let policy = RefuseFirstNoteBy(me.public_key(), AtomicUsize::new(0));
        Self::on(me, LocalRelay::builder().write_policy(policy)).await
    }

    /// A relay that says nothing about a note by `me`, and does not store it, until the
    /// semaphore has a permit to give.
    pub async fn holding_notes_by(me: &Keys) -> Result<(Self, Arc<Semaphore>)> {
        let gate = Arc::new(Semaphore::new(0));
        let policy = HoldNotesBy(me.public_key(), Arc::clone(&gate));
        let world = Self::on(me.clone(), LocalRelay::builder().write_policy(policy)).await?;

        Ok((world, gate))
    }

    pub async fn refusing_queries() -> Result<Self> {
        Self::on(
            Keys::generate(),
            LocalRelay::builder().query_policy(RefuseQueries),
        )
        .await
    }

    /// A relay on a port of the caller's choice.
    pub async fn on_port(port: u16, me: Keys) -> Result<Self> {
        Self::on(me, LocalRelay::builder().port(port)).await
    }

    async fn on(me: Keys, relay: LocalRelayBuilder) -> Result<Self> {
        let relay = relay.build();
        relay.run().await?;
        let url = relay.url().await;
        let client = Client::new();
        client.add_relay(&url).await?;
        client.connect().await;

        Ok(Self {
            me,
            relay,
            client,
            url,
        })
    }

    pub fn config(&self) -> String {
        let Ok(nsec) = self.me.secret_key().to_bech32();
        self.config_with_key(&nsec)
    }

    pub fn config_with_key(&self, key: &str) -> String {
        format!(r#"{{"key": "{key}", "relays": ["{}"]}}"#, self.url)
    }

    /// [`Self::config`], with the relay of `other` added.
    pub fn config_with_relay_of(&self, other: &Self) -> String {
        let Ok(nsec) = self.me.secret_key().to_bech32();
        format!(
            r#"{{"key": "{nsec}", "relays": ["{}", "{}"]}}"#,
            self.url, other.url
        )
    }

    /// Stop the relay, closing its connections, and answer with the port it was on, free
    /// for the next one.
    pub async fn stop(self) -> Result<u16> {
        let port = Url::from(self.url.clone())
            .port()
            .ok_or_else(|| color_eyre::eyre::eyre!("no port in {}", self.url))?;
        // Again and again, since the listener and each connection hear it only while they
        // wait for something. The port is free once the listener has.
        self.relay.shutdown();
        timeout(DEADLINE, async {
            while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                self.relay.shutdown();
                sleep(POLL).await;
            }
        })
        .await?;
        tokio::spawn(async move {
            for _ in 0..100 {
                self.relay.shutdown();
                sleep(POLL).await;
            }
        });

        Ok(port)
    }

    /// [`Self::config`], with these keybindings added: the inside of the `Home` table.
    pub fn config_with_keybindings(&self, bindings: &str) -> String {
        let Ok(nsec) = self.me.secret_key().to_bech32();
        format!(
            r#"{{"key": "{nsec}", "relays": ["{}"], "keybindings": {{"Home": {{{bindings}}}}}}}"#,
            self.url
        )
    }

    /// The configuration of somebody who copied the one v0.1.1 shipped, added what it
    /// left out, and gave `f` an action nostui no longer has.
    pub fn v0_1_1_config(&self) -> String {
        let Ok(nsec) = self.me.secret_key().to_bech32();
        format!(
            r#"{{
                "privatekey": "{nsec}",
                "relays": ["{}"],
                "styles": {{"Home": {{"name": "bold red"}}}},
                "keybindings": {{"Home": {{
                    "<up>": "ScrollUp", "<k>": "ScrollUp",
                    "<down>": "ScrollDown", "<j>": "ScrollDown",
                    "<home>": "ScrollToTop", "<g>": "ScrollToTop",
                    "<end>": "ScrollToBottom", "<Shift-g>": "ScrollToBottom",
                    "<f>": "Refresh", "<t>": "Repost", "<esc>": "Unselect",
                    "<q>": "Quit", "<Ctrl-d>": "Quit", "<Ctrl-c>": "Quit",
                    "<Ctrl-z>": "Suspend", "<n>": "NewTextNote",
                    "<r>": "ReplyTextNote", "<Ctrl-p>": "SubmitTextNote"
                }}}}
            }}"#,
            self.url
        )
    }

    #[cfg(target_os = "linux")]
    pub fn config_with_music_status(&self) -> String {
        let Ok(nsec) = self.me.secret_key().to_bech32();
        format!(
            r#"{{"key": "{nsec}", "relays": ["{}"], "nip-38": {{"enabled": true}}}}"#,
            self.url
        )
    }

    /// Put an event on the relay, dated `age` seconds ago.
    async fn publish(&self, author: &Keys, event: EventBuilder, age: u64) -> Result<Event> {
        let created_at = Timestamp::now() - Duration::from_secs(age);
        self.send(author, event.custom_created_at(created_at)).await
    }

    async fn send(&self, author: &Keys, event: EventBuilder) -> Result<Event> {
        let event = event.finalize(author)?;
        let output = self.client.send_event(&event).await?;
        assert!(output.failed.is_empty(), "the relay took it: {output:?}");

        Ok(event)
    }

    pub async fn note(&self, author: &Keys, content: &str, age: u64) -> Result<Event> {
        self.publish(author, EventBuilder::new(Kind::TextNote, content), age)
            .await
    }

    /// A note dated past the moment nostui started, which the page of older notes it
    /// asked for stops at. Dated now, it could fall in the same second and arrive as part
    /// of that page, and would say nothing about the subscription for new ones.
    pub async fn new_note(&self, author: &Keys, content: &str) -> Result<Event> {
        let note = EventBuilder::new(Kind::TextNote, content)
            .custom_created_at(Timestamp::now() + Duration::from_secs(60));
        self.send(author, note).await
    }

    /// A note tagging the account nostui is signed in with.
    pub async fn mention(&self, author: &Keys, content: &str, age: u64) -> Result<Event> {
        let note =
            EventBuilder::new(Kind::TextNote, content).tag(Tag::public_key(self.me.public_key()));
        self.publish(author, note, age).await
    }

    pub async fn name(&self, author: &Keys, name: &str) -> Result<Event> {
        let metadata = Metadata::new().name(name).as_json();
        self.publish(author, EventBuilder::new(Kind::Metadata, metadata), 60)
            .await
    }

    /// Make the signed-in account follow these.
    pub async fn follow(&self, followed: &[&Keys]) -> Result<Event> {
        let tags = followed
            .iter()
            .map(|keys| Tag::public_key(keys.public_key()));
        let contacts = EventBuilder::new(Kind::ContactList, "").tags(tags);
        self.publish(&self.me, contacts, 60).await
    }

    /// What the relay holds from the signed-in account, newest first.
    pub async fn events_by_me(&self, kind: Kind) -> Result<BTreeSet<Event>> {
        let filter = Filter::new().author(self.me.public_key()).kind(kind);

        Ok(self.client.fetch_events(filter).timeout(DEADLINE).await?)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.relay.shutdown();
    }
}
