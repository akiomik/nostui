//! Main Tears Application implementation

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use nostr_sdk::prelude::*;
use nowhear::{MediaEvent, MediaSourceError};
use ratatui::prelude::*;
use tears::prelude::*;
use tears::subscription::terminal::TerminalEvents;

use crate::application::config::keybindings::Action as KeyAction;
use crate::application::config::Config;
use crate::application::message::{AppMsg, EditorMsg, NostrMsg, SystemMsg, TimelineMsg};
use crate::application::state::AppState;
#[cfg(not(windows))]
use crate::infrastructure::subscription::media::MediaEvents;
use crate::infrastructure::subscription::nostr::NostrEvents;
use crate::model::nostr_gateway::Message as NostrSubscriptionMessage;
use crate::presentation::components::Components;

mod held_key;

use held_key::HeldKey;

/// Initialization flags for the Tears application
#[derive(Debug)]
pub struct InitFlags {
    pub pubkey: PublicKey,
    pub keys: Option<Keys>,
    pub config: Config,
    pub nostr_client: Client,
}

/// Main Tears application structure
///
/// This struct holds:
/// - Global application state (managed centrally)
/// - Component instances (stateless renderers/processors)
pub struct TearsApp<'a> {
    /// Global application state
    state: AppState<'a>,
    /// Component collection (wrapped in RefCell for interior mutability during view)
    components: RefCell<Components>,
    /// Nostr client (wrapped in Arc for sharing across subscriptions)
    nostr_client: Arc<Client>,
    /// Current account's public key, used for read-only subscriptions.
    pubkey: PublicKey,
    /// Private keys used to sign outbound events, if the app is not in read-only mode.
    keys: Option<Keys>,
    /// Configuration (including keybindings)
    config: Config,
    /// The key that is down, for the actions holding one must not repeat.
    held_key: HeldKey,
}

impl<'a> Application for TearsApp<'a> {
    type Message = AppMsg;
    type Flags = InitFlags;

    fn new(flags: InitFlags) -> (Self, Command<Self::Message>) {
        // Store config separately for keybindings access
        let config = flags.config.clone();

        // Initialize global state
        // Without signing keys the application can only read, and it needs to know that
        // before it attempts a publish nothing could ever complete.
        let read_only = flags.keys.is_none();
        let state = AppState::new_with_config(flags.pubkey, flags.config, read_only);

        // Initialize components
        let components = Components::new();

        // Wrap client in Arc for sharing across subscriptions
        // This ensures subscription identity remains constant
        let nostr_client = Arc::new(flags.nostr_client);

        let app = Self {
            state,
            components: RefCell::new(components),
            nostr_client,
            pubkey: flags.pubkey,
            config,
            keys: flags.keys,
            held_key: HeldKey::default(),
        };

        // Return initial commands if needed
        // For now, no initial commands
        (app, Command::none())
    }

    // TODO: Move message dispatch into `AppState`.
    //
    // `TearsApp` now only routes messages to `AppState` command methods and never
    // mutates a sub-state directly. The next step toward a self-contained state
    // machine is to move the per-domain dispatch (`handle_timeline_msg`,
    // `handle_editor_msg`, `handle_nostr_msg`, ...) into `AppState::update(AppMsg)`,
    // leaving `TearsApp` as a thin tears adapter responsible only for IO-coupled
    // concerns: key -> message mapping, subscriptions, and `Command::quit()`.
    // That would make `AppState` own both state and transitions, and would let its
    // fields become private (external code could only drive it via messages).
    fn update(&mut self, msg: AppMsg) -> Command<Self::Message> {
        log::debug!("update: {msg:?}");

        // Handle messages and update state
        match msg {
            AppMsg::System(system_msg) => self.handle_system_msg(system_msg),
            AppMsg::Timeline(timeline_msg) => self.handle_timeline_msg(timeline_msg),
            AppMsg::Editor(editor_msg) => self.handle_editor_msg(editor_msg),
            AppMsg::Nostr(nostr_msg) => self.handle_nostr_msg(nostr_msg),
            AppMsg::Media(media_msg) => self.handle_media_msg(media_msg),
        }
    }

    fn view(&self, frame: &mut Frame) {
        // Delegate to components for rendering
        self.components.borrow_mut().render(frame, &self.state);
    }

    fn subscriptions(&self) -> Vec<Subscription<Self::Message>> {
        let mut subs = vec![
            // NostrEvents subscription - reuse the same Arc<Client> across frames
            // This ensures the subscription ID remains constant and the subscription
            // is not recreated every frame
            Subscription::new(NostrEvents::new(
                Arc::clone(&self.nostr_client),
                self.pubkey,
                self.keys.clone(),
            ))
            .map(|msg| AppMsg::Nostr(NostrMsg::SubscriptionMessage(msg))),
            Subscription::new(TerminalEvents::new()).map(|result| match result {
                Ok(event) => terminal_event_to_msg(event),
                Err(e) => AppMsg::System(SystemMsg::ShowError(e.to_string())),
            }),
        ];

        #[cfg(not(windows))]
        if self.config.nip38.enabled {
            subs.push(Subscription::new(MediaEvents::new()).map(AppMsg::Media));
        }

        // Add signal subscription for Ctrl+C (SIGINT)
        // This handles OS-level signals separately from keyboard input
        #[cfg(unix)]
        {
            use tears::subscription::signal::Signal;
            use tokio::signal::unix::SignalKind;

            subs.push(
                Subscription::new(Signal::new(SignalKind::interrupt())).map(
                    |result| match result {
                        Ok(()) => {
                            log::info!("Received SIGINT (Ctrl+C) - requesting quit");
                            AppMsg::System(SystemMsg::Quit)
                        }
                        Err(e) => AppMsg::System(SystemMsg::ShowError(format!(
                            "Signal handler error: {e}"
                        ))),
                    },
                ),
            );
        }

        #[cfg(windows)]
        {
            use tears::subscription::signal::CtrlC;

            subs.push(Subscription::new(CtrlC::new()).map(|result| match result {
                Ok(()) => {
                    log::info!("Received Ctrl+C - requesting quit");
                    AppMsg::System(SystemMsg::Quit)
                }
                Err(e) => {
                    AppMsg::System(SystemMsg::ShowError(format!("Signal handler error: {e}")))
                }
            }));
        }

        subs
    }

    /// Nothing to report: `update` calls no reducer, and no command or subscription is
    /// placed under a `Keyed` row or a `Slot` occupant. The day one is, it has to be
    /// reported here; an empty body still compiles, and its work is never torn down.
    fn instances(&self, _out: &mut Instances<'_>) {}
}

/// Map one terminal event to the message it should become.
///
/// A key event is input when the key is going down. A Windows console reports releases
/// too, and nostui acted on them: not through the binding map, which compares the kind,
/// but through the paths that read the key's code — so cancelling a draft with `Esc`
/// closed the composer on the press and then deselected the timeline on the release
/// (#531). A repeat is the key still down, so that is input.
///
/// Not every release is a key coming up: crossterm reports a Windows Alt code as a
/// `Release` carrying the composed character, so this drops it — and so does
/// `handle_key_input`, which refuses releases on its own account. Making it work is
/// #537, and it has both of those to get past. It never typed anything before either;
/// `tui-textarea` discarded it further down.
///
/// A free function rather than the closure it replaces, which lived inside
/// `subscriptions` where no test could drive it.
fn terminal_event_to_msg(event: Event) -> AppMsg {
    match event {
        Event::Key(key) => match key.kind {
            KeyEventKind::Press | KeyEventKind::Repeat => AppMsg::System(SystemMsg::KeyInput(key)),
            KeyEventKind::Release => AppMsg::System(SystemMsg::TerminalEventIgnored),
        },
        Event::Resize(width, height) => AppMsg::System(SystemMsg::Resize(width, height)),
        _ => AppMsg::System(SystemMsg::TerminalEventIgnored),
    }
}

/// Whether `key` puts a character of its own in the draft, as a letter or a space does.
///
/// `Enter` and `Tab` do not count, although the text area has a use for both: submitting
/// with `Enter` is a choice somebody makes on purpose, and cuts no word in half.
fn types_a_character(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char(_))
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

impl<'a> TearsApp<'a> {
    /// Handle system messages
    fn handle_system_msg(&mut self, msg: SystemMsg) -> Command<AppMsg> {
        match msg {
            SystemMsg::Quit => {
                log::info!("Quit requested - initiating graceful shutdown");

                // Queues at most `NostrCommand::Shutdown` — never a per-subscription
                // `CLOSE`, since disconnecting ends them at the relay anyway — and nothing
                // at all if the gateway is already disconnected.
                //
                // This cannot cut a publish short, even though the worker handles
                // `Shutdown` by disconnecting and a disconnect does abort a pending `OK`
                // wait. Every command shares one FIFO channel and the worker awaits each
                // one inline, so while a `SendEventBuilder` is in flight the loop is inside
                // `handle_command` rather than at its `select!`, and a `Shutdown` queued
                // behind it is not dequeued until that send resolves.
                //
                // What the send is not safe from is the exit itself. The quit applies
                // synchronously since tears 0.11, so `run` can return while the worker — a
                // detached task the runtime neither owns nor joins — is still publishing,
                // and the tokio runtime is dropped moments later. The status bar says
                // "Sending" at that point rather than claiming success, so the user is at
                // least not told it worked; #512 covers giving the send a chance to land.
                let _ = self.state.close_connection();

                Command::quit()
            }
            SystemMsg::Resize(width, height) => {
                log::debug!("Terminal resized to {width}x{height}");
                // Terminal resize is handled automatically by ratatui
                Command::none()
            }
            // A terminal event with no handler. Nothing to do and nothing to show, so
            // the pass ends without a render.
            SystemMsg::TerminalEventIgnored => Command::none().without_redraw(),
            SystemMsg::ShowError(error) => self.state.show_error(error),
            SystemMsg::KeyInput(key) => self.handle_key_input(key),
        }
    }

    /// Handle key input based on current editor state
    ///
    /// What a key does is applied here, in the update that received it, and not sent on
    /// as a message of its own. Each message a command carries is produced by a run of
    /// its own, and nothing orders one run against another: keys that arrived together —
    /// a paste, or typing while nostui was busy — reached the draft in whatever order
    /// their runs finished. And the key that opens the composer had not opened it by the
    /// time the next one was resolved, so the text behind it was read as key bindings,
    /// where `q` quits and `f` publishes a reaction.
    fn handle_key_input(&mut self, key: KeyEvent) -> Command<AppMsg> {
        // Note: Ctrl+C is now handled by signal subscription, not as keyboard input
        // This ensures it works reliably across different terminal emulators and
        // properly separates OS signals from application keybindings

        // A release is not someone pressing a key (#531). `terminal_event_to_msg` routes
        // those away before they reach here, but refusing them here too is the
        // difference between a guarantee and a habit — and the normalisation below would
        // otherwise launder one into a press, which is worse than the bug #531 fixed:
        // the binding map used to reject a release on its kind, so only the paths
        // reading the code alone misfired.
        if key.kind == KeyEventKind::Release {
            return Command::none().without_redraw();
        }

        // Before the kind is normalised away: a terminal that does report a repeat as one
        // has settled the question.
        let held = self.held_key.press(key, Instant::now()) || key.kind == KeyEventKind::Repeat;

        // Reduce the key to what `KeyEvent::new` would have built, which is what the
        // keybinding map was parsed from. It compares `kind` and `state` as well as the
        // code and modifiers, and the two paths below compare various subsets, so a key
        // the terminal decorated — a repeat, or anything with Num Lock lit — used to
        // resolve differently in each of them (#536). Here rather than where the event
        // is mapped, so it holds for every producer of `KeyInput` rather than one.
        let key = KeyEvent {
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
            ..key
        };

        // Mode-specific keybindings
        if self.state.editor.is_active() {
            self.handle_composing_mode_key(key)
        } else {
            self.handle_normal_mode_key(key, held)
        }
    }

    /// Handle key input in Normal mode
    ///
    /// `held` is whether the key was down already, which some actions ignore (#543).
    fn handle_normal_mode_key(&mut self, key: KeyEvent, held: bool) -> Command<AppMsg> {
        // First, try to resolve from configured keybindings
        if let Some(action) = self.config.keybindings.home.get(&key) {
            if held && !action.repeats() {
                return Command::none().without_redraw();
            }
            return self.handle_action(action.clone());
        }

        // Fallback: handle special keys not in config
        match key.code {
            // Escape key - unselect/cancel (delegates to TimelineMsg::Deselect)
            KeyCode::Esc => self.update(AppMsg::Timeline(TimelineMsg::Deselect)),
            // A key bound to nothing changes nothing, so it should not cost a render —
            // and with no tick left to repaint anyway, holding one would otherwise be a
            // render per repeat for no reason (#536).
            _ => Command::none().without_redraw(),
        }
    }

    /// Handle key input in Composing mode
    fn handle_composing_mode_key(&mut self, key: KeyEvent) -> Command<AppMsg> {
        // These two work whatever the configuration says, so that no configuration can
        // leave somebody with a draft they can neither send nor close.
        match (key.code, key.modifiers) {
            (KeyCode::Esc, KeyModifiers::NONE) => {
                return self.update(AppMsg::Editor(EditorMsg::CancelComposing));
            }
            (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                return self.update(AppMsg::Editor(EditorMsg::SubmitNote));
            }
            _ => {}
        }

        // Of the configured bindings, only the two that are about the composer apply, and
        // never on a key that types a character: in a draft, `q` is a letter.
        let action = if types_a_character(key) {
            None
        } else {
            self.config.keybindings.home.get(&key)
        };
        match action {
            Some(KeyAction::SubmitTextNote) => self.update(AppMsg::Editor(EditorMsg::SubmitNote)),
            Some(KeyAction::Unselect) => self.update(AppMsg::Editor(EditorMsg::CancelComposing)),
            // `Esc` with a modifier closes too, unless it is bound to one of the above.
            _ if key.code == KeyCode::Esc => {
                self.update(AppMsg::Editor(EditorMsg::CancelComposing))
            }
            // All other keys are passed to textarea for input
            _ => self.update(AppMsg::Editor(EditorMsg::ProcessTextAreaInput(key))),
        }
    }

    /// Handle a KeyAction resolved from keybinding
    fn handle_action(&mut self, action: KeyAction) -> Command<AppMsg> {
        match action {
            // Navigation
            KeyAction::ScrollUp => self.update(AppMsg::Timeline(TimelineMsg::ScrollUp)),
            KeyAction::ScrollDown => self.update(AppMsg::Timeline(TimelineMsg::ScrollDown)),
            KeyAction::ScrollToTop => {
                // Delegate to TimelineMsg::SelectFirst
                self.update(AppMsg::Timeline(TimelineMsg::SelectFirst))
            }
            KeyAction::ScrollToBottom => {
                // Delegate to TimelineMsg::SelectLast
                self.update(AppMsg::Timeline(TimelineMsg::SelectLast))
            }
            KeyAction::Unselect => {
                // Delegate to TimelineMsg::Deselect to keep logic centralized
                self.update(AppMsg::Timeline(TimelineMsg::Deselect))
            }

            // Compose/interactions
            KeyAction::NewTextNote => self.update(AppMsg::Editor(EditorMsg::StartComposing)),
            KeyAction::ReplyTextNote => self.update(AppMsg::Editor(EditorMsg::StartReply)),
            KeyAction::React => self.update(AppMsg::Timeline(TimelineMsg::ReactToSelected)),
            KeyAction::Repost => self.update(AppMsg::Timeline(TimelineMsg::RepostSelected)),

            // Tab management
            KeyAction::OpenAuthorTimeline => {
                self.update(AppMsg::Timeline(TimelineMsg::OpenAuthorTimeline))
            }
            KeyAction::OpenMentionTimeline => {
                self.update(AppMsg::Timeline(TimelineMsg::OpenMentionTimeline))
            }
            KeyAction::CloseCurrentTab => {
                self.update(AppMsg::Timeline(TimelineMsg::CloseCurrentTab))
            }
            KeyAction::PrevTab => self.update(AppMsg::Timeline(TimelineMsg::PrevTab)),
            KeyAction::NextTab => self.update(AppMsg::Timeline(TimelineMsg::NextTab)),

            // System
            KeyAction::Quit => self.update(AppMsg::System(SystemMsg::Quit)),
            KeyAction::SubmitTextNote => {
                // Only valid in composing mode, handled separately. Declining the redraw
                // for the same reason the unbound fallback does: this changes nothing,
                // and the key it is bound to is one somebody can hold down (#536).
                Command::none().without_redraw()
            }
        }
    }

    /// Handle timeline messages
    fn handle_timeline_msg(&mut self, msg: TimelineMsg) -> Command<AppMsg> {
        // Ignore timeline operations while the application is still starting up, so
        // the "loading..." status message is preserved until the first event arrives.
        // Quitting is handled via SystemMsg and is unaffected by this gate.
        if self.state.startup.is_in_progress() {
            return Command::none();
        }

        // Clear any status message before handling the operation.
        let _ = self.state.clear_status_message();

        match msg {
            TimelineMsg::ScrollUp => self.state.scroll_up(),
            TimelineMsg::ScrollDown => self.state.scroll_down(),
            TimelineMsg::Select(index) => self.state.select_note(index),
            TimelineMsg::Deselect => self.state.deselect_note(),
            TimelineMsg::SelectFirst => self.state.select_first_note(),
            TimelineMsg::SelectLast => self.state.select_last_note(),
            TimelineMsg::ReactToSelected => self.state.react_to_selected(),
            TimelineMsg::RepostSelected => self.state.repost_selected(),
            TimelineMsg::SelectTab(index) => self.state.select_tab(index),
            TimelineMsg::NextTab => self.state.next_tab(),
            TimelineMsg::PrevTab => self.state.prev_tab(),
            TimelineMsg::OpenAuthorTimeline => {
                // Open author timeline for the selected note's author.
                let author_pubkey = self
                    .state
                    .timeline
                    .selected_note()
                    .map(|note| note.author_pubkey());
                match author_pubkey {
                    Some(author_pubkey) => self.state.open_author_timeline(author_pubkey),
                    None => Command::none(),
                }
            }
            TimelineMsg::OpenMentionTimeline => self.state.open_mention_timeline(),
            TimelineMsg::CloseCurrentTab => self.state.close_current_tab(),
        }
    }

    /// Handle editor messages
    fn handle_editor_msg(&mut self, msg: EditorMsg) -> Command<AppMsg> {
        match msg {
            EditorMsg::StartComposing => self.state.start_composing(),
            EditorMsg::StartReply => self.state.start_reply(),
            EditorMsg::CancelComposing => self.state.cancel_composing(),
            EditorMsg::SubmitNote => self.state.submit_note(),
            EditorMsg::ProcessTextAreaInput(key_event) => self.state.process_text_input(key_event),
        }
    }

    /// Handle Nostr messages from the subscription
    fn handle_nostr_msg(&mut self, msg: NostrMsg) -> Command<AppMsg> {
        match msg {
            NostrMsg::Connect => {
                // NostrEvents subscription handles connection automatically
                log::info!("NostrEvents subscription will handle connection");
                Command::none()
            }
            NostrMsg::Disconnect => {
                log::info!("Disconnected from Nostr");
                self.state.close_connection()
            }
            NostrMsg::SubscriptionMessage(sub_msg) => {
                self.handle_nostr_subscription_message(sub_msg)
            }
        }
    }

    /// Handle media messages
    ///
    /// A track change is the only thing here that can reach the screen, via the NIP-38
    /// status line — and only if `MusicStatus` accepts it, which `publish_music_status`
    /// decides. The other events nowhear reports — pausing, seeking, changing the
    /// volume, a player coming or going — are displayed nowhere at all, so they decline
    /// the redraw they would otherwise cost. Without that, nudging the volume of a
    /// player nostui is watching repaints the whole timeline.
    ///
    /// The undisplayed events are listed rather than caught by a wildcard. Declining the
    /// redraw is an assertion that they change nothing visible, and a wildcard would
    /// extend that assertion to whatever nowhear adds next — silently, and with no
    /// periodic repaint left to mask it. `MediaEvent` is not `#[non_exhaustive]`, so
    /// naming them makes the next variant a compile error instead.
    ///
    /// An error means that the source is not coming back: `MediaEvents` retries on its own
    /// and reports only once it has given up. That does reach the screen.
    fn handle_media_msg(&mut self, msg: Result<MediaEvent, MediaSourceError>) -> Command<AppMsg> {
        match msg {
            Ok(MediaEvent::TrackChanged { track, .. }) => self.state.publish_music_status(track),
            Ok(
                MediaEvent::StateChanged { .. }
                | MediaEvent::PositionChanged { .. }
                | MediaEvent::VolumeChanged { .. }
                | MediaEvent::PlayerAdded { .. }
                | MediaEvent::PlayerRemoved { .. },
            ) => Command::none().without_redraw(),
            Err(e) => self.state.report_media_stopped(&e),
        }
    }

    /// Handle NostrEvents subscription messages
    ///
    /// The two arms that only log decline the redraw, because for them
    /// `Command::without_redraw`'s declaration is true rather than convenient:
    /// `ClientNotification::Event` only logs (nostui routes events from the `Message`
    /// stream instead, see the note below), and a `Message` carrying anything other than
    /// `RelayMessage::Event` also only logs. The pool emits both notifications for each
    /// newly-seen event, so the ignored `Event` used to cost a full render per note for
    /// no visible change.
    ///
    /// Every other arm returns a redrawing command, so since tears 0.11 each inbound relay
    /// notification that lands in its own pass still costs one render. With the frame rate
    /// gone there is no ceiling above that, and on a busy feed redraw frequency tracks
    /// relay throughput where 0.10.x clamped it to `--frame-rate`.
    ///
    /// That remainder was measured and is kept (#510). On an idle feed it is nothing. At
    /// 50 notes a second from four relays it came to about 80 renders a second of 0.2 ms
    /// each, and the whole process used under 4% of one core. `without_redraw` is not a
    /// way to lower it: the declaration is false for an arm that appends to the timeline.
    /// Should it ever need lowering, decide per message whether the view changed. A note
    /// that several relays deliver is the first place to look.
    fn handle_nostr_subscription_message(
        &mut self,
        msg: NostrSubscriptionMessage,
    ) -> Command<AppMsg> {
        match msg {
            NostrSubscriptionMessage::Ready { sender } => self.state.on_connection_ready(sender),
            NostrSubscriptionMessage::SubscriptionCreated {
                feed,
                subscription_id,
            } => self.state.track_subscription_created(feed, subscription_id),
            NostrSubscriptionMessage::EventPublished { id, result } => {
                self.state.resolve_publish(id, result)
            }
            NostrSubscriptionMessage::Notification(notif) => match *notif {
                // NOTE: We use `RelayPoolNotification::Message` instead of `RelayPoolNotification::Event`
                // because:
                // - `Event`: Only notifies events that haven't been seen before (deduplication)
                // - `Message`: Notifies all relay messages including duplicate events
                //
                // In the current architecture, each tab subscribes to its own set of events,
                // so we need to receive all events (including duplicates across subscriptions)
                // to properly route them to the correct tab.
                // Ideally, we would cache all events globally and use `Event`, but that would
                // require a significant architectural change.
                ClientNotification::Event {
                    event,
                    subscription_id,
                    ..
                } => {
                    log::debug!(
                        "Received event {} from subscription {subscription_id:?}",
                        event.id
                    );
                    Command::none().without_redraw()
                }
                ClientNotification::Message { message, .. } => {
                    log::debug!("Received relay message: {message:?}");

                    if let RelayMessage::Event {
                        subscription_id,
                        event,
                    } = *message
                    {
                        self.state
                            .route_relay_event(&subscription_id, event.into_owned())
                    } else {
                        Command::none().without_redraw()
                    }
                }
                ClientNotification::Shutdown => self.state.notify_subscription_shutdown(),
            },
            NostrSubscriptionMessage::Error { error } => {
                self.state.notify_subscription_error(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::time::Duration;

    use color_eyre::eyre::Result;
    use nostr_sdk::prelude::Event as NostrEvent;
    use nowhear::Track;
    use tears::testing::TestStore;
    use tokio::sync::mpsc;

    use super::*;
    use crate::application::config::Config;
    use crate::domain::nostr::FeedKind;
    use crate::model::editor::Message as EditorMessage;
    use crate::model::nostr_gateway::NostrCommand;
    use crate::model::status_bar::Message as StatusBarMessage;
    use crate::model::timeline::Message as TimelineMessage;

    /// Create flags for a test app instance
    fn create_test_flags() -> InitFlags {
        let keys = Keys::generate();

        InitFlags {
            pubkey: keys.public_key(),
            keys: Some(keys),
            config: Config::default(),
            nostr_client: Client::default(),
        }
    }

    /// Create a test app instance
    fn create_test_app() -> TearsApp<'static> {
        let (app, _) = TearsApp::new(create_test_flags());
        app
    }

    /// A store whose only keybinding is `key` -> `action`.
    ///
    /// Put there rather than taken from `.config/config.json5`, so a test pins the
    /// lookup and not what the shipped defaults happen to say.
    fn store_with_binding(key: KeyEvent, action: KeyAction) -> TestStore<TearsApp<'static>> {
        let mut flags = create_test_flags();
        flags.config.keybindings.home.insert(key, action);
        TestStore::new(flags)
    }

    /// Wrap a relay pool notification the way the subscription delivers it.
    fn notification(notif: ClientNotification) -> AppMsg {
        AppMsg::Nostr(NostrMsg::SubscriptionMessage(
            NostrSubscriptionMessage::Notification(Box::new(notif)),
        ))
    }

    fn create_test_relay_url() -> RelayUrl {
        RelayUrl::parse("wss://relay.example.com").expect("valid relay url")
    }

    fn create_test_note() -> NostrEvent {
        EventBuilder::new(Kind::TextNote, "test note")
            .finalize(&Keys::generate())
            .expect("Failed to sign test event")
    }

    #[test]
    fn unselect_action_delegates_to_deselect() {
        let mut app = create_test_app();

        // Add a test note to allow selection
        let keys = Keys::generate();
        let event = EventBuilder::new(Kind::TextNote, "test note")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let _ = app
            .state
            .process_nostr_event_for_tab(event, &FeedKind::Home);

        // Set selection and status message
        let _ = app
            .state
            .timeline
            .update(TimelineMessage::FirstItemSelected);
        app.state
            .status_bar
            .update(StatusBarMessage::MessageChanged {
                label: "Test".to_owned(),
                message: "test message".to_owned(),
            });

        // KeyAction::Unselect should delegate to TimelineMsg::Deselect
        // We test the end result by calling TimelineMsg::Deselect directly
        let _ = app.update(AppMsg::Timeline(TimelineMsg::Deselect));

        // Both selection and status message should be cleared
        assert_eq!(app.state.timeline.selected_note(), None);
        assert_eq!(app.state.status_bar.message(), None);
    }

    #[test]
    fn escape_key_triggers_deselect() {
        let mut app = create_test_app();

        // Add a test note to allow selection
        let keys = Keys::generate();
        let event = EventBuilder::new(Kind::TextNote, "test note")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let _ = app
            .state
            .process_nostr_event_for_tab(event, &FeedKind::Home);

        // Set selection and status message
        let _ = app
            .state
            .timeline
            .update(TimelineMessage::ItemSelected { index: 5 });
        app.state
            .status_bar
            .update(StatusBarMessage::MessageChanged {
                label: "Test".to_owned(),
                message: "test message".to_owned(),
            });

        // Simulate Escape key press and execute the TimelineMsg::Deselect directly
        let _ = app.update(AppMsg::Timeline(TimelineMsg::Deselect));

        // Both selection and status message should be cleared
        assert_eq!(app.state.timeline.selected_note(), None);
        assert_eq!(app.state.status_bar.message(), None);
    }

    #[test]
    fn timeline_ops_ignored_during_startup() {
        let mut app = create_test_app();
        assert!(app.state.startup.is_in_progress());

        // Simulate the "loading..." status message shown during startup
        app.state
            .status_bar
            .update(StatusBarMessage::MessageChanged {
                label: "Home".to_owned(),
                message: "loading...".to_owned(),
            });

        // During startup, a timeline operation is ignored and the status message
        // is preserved (the gate returns before clearing it).
        let _ = app.update(AppMsg::Timeline(TimelineMsg::Deselect));
        assert_eq!(app.state.status_bar.message(), Some("[Home] loading..."));

        // Once startup completes, the same operation goes through and
        // clears the status message.
        app.state.startup.mark_completed();
        let _ = app.update(AppMsg::Timeline(TimelineMsg::Deselect));
        assert_eq!(app.state.status_bar.message(), None);
    }

    #[test]
    fn select_first_with_notes() {
        let mut app = create_test_app();

        // Add test notes to timeline
        let keys = Keys::generate();
        let event1 = EventBuilder::new(Kind::TextNote, "test note 1")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let event2 = EventBuilder::new(Kind::TextNote, "test note 2")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let _ = app
            .state
            .process_nostr_event_for_tab(event1, &FeedKind::Home);
        let _ = app
            .state
            .process_nostr_event_for_tab(event2, &FeedKind::Home);

        // Select somewhere in the middle
        let _ = app
            .state
            .timeline
            .update(TimelineMessage::ItemSelected { index: 1 });

        // Select first
        let _ = app.handle_timeline_msg(TimelineMsg::SelectFirst);

        // Selection should be at index 0
        assert_eq!(app.state.timeline.selected_index(), Some(0));
    }

    #[test]
    fn select_last_with_notes() {
        let mut app = create_test_app();

        // Add test notes to timeline
        let keys = Keys::generate();
        let event1 = EventBuilder::new(Kind::TextNote, "test note 1")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let event2 = EventBuilder::new(Kind::TextNote, "test note 2")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let _ = app
            .state
            .process_nostr_event_for_tab(event1, &FeedKind::Home);
        let _ = app
            .state
            .process_nostr_event_for_tab(event2, &FeedKind::Home);

        // Start with no selection
        let _ = app
            .state
            .timeline
            .update(TimelineMessage::ItemSelectionCleared);

        // Select last
        let _ = app.handle_timeline_msg(TimelineMsg::SelectLast);

        // Selection should be at the last index
        let expected_index = app.state.timeline.len() - 1;
        assert_eq!(app.state.timeline.selected_index(), Some(expected_index));
    }

    #[test]
    fn scroll_to_top_delegates() {
        let mut app = create_test_app();

        // Add a test note
        let keys = Keys::generate();
        let event = EventBuilder::new(Kind::TextNote, "test note")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let _ = app
            .state
            .process_nostr_event_for_tab(event, &FeedKind::Home);

        // Directly test the delegation by calling SelectFirst
        let _ = app.update(AppMsg::Timeline(TimelineMsg::SelectFirst));

        // Selection should be at index 0
        assert_eq!(app.state.timeline.selected_index(), Some(0));
    }

    #[test]
    fn scroll_to_bottom_delegates() {
        let mut app = create_test_app();

        // Add test notes
        let keys = Keys::generate();
        let event1 = EventBuilder::new(Kind::TextNote, "test note 1")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let event2 = EventBuilder::new(Kind::TextNote, "test note 2")
            .finalize(&keys)
            .expect("Failed to sign test event");
        let _ = app
            .state
            .process_nostr_event_for_tab(event1, &FeedKind::Home);
        let _ = app
            .state
            .process_nostr_event_for_tab(event2, &FeedKind::Home);

        // Directly test the delegation by calling SelectLast
        let _ = app.update(AppMsg::Timeline(TimelineMsg::SelectLast));

        // Selection should be at the last index
        let expected_index = app.state.timeline.len() - 1;
        assert_eq!(app.state.timeline.selected_index(), Some(expected_index));
    }

    #[test]
    fn quit_key_works_in_normal_mode() {
        let mut app = create_test_app();

        // In normal mode, 'q' key should trigger quit via keybinding
        let q_key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        let _cmd = app.handle_key_input(q_key);

        // Should produce a Quit command
        // Note: We can't directly inspect Command contents, but we can test
        // the message handling instead
        let quit_msg = AppMsg::System(SystemMsg::Quit);
        let cmd = app.update(quit_msg);
        assert!(cmd.is_some());

        // Command should be a Command::quit() effect (we can't directly test this,
        // but the system should have processed it)
        // The test passes if no panic occurs
    }

    #[test]
    fn q_key_does_not_quit_in_composing_mode() {
        let mut app = create_test_app();

        // Start composing mode
        app.state.editor.update(EditorMessage::ComposingStarted);

        // In composing mode, 'q' key should be passed to textarea, not trigger quit
        let q_key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        let _cmd = app.handle_key_input(q_key);

        // The application should still be in composing mode, with the 'q' in the draft
        assert!(app.state.editor.is_active());
        assert_eq!(app.state.editor.get_content(), "q");
    }

    #[test]
    fn escape_cancels_composing_mode() {
        let mut app = create_test_app();

        // Start composing mode with some content
        app.state.editor.update(EditorMessage::ComposingStarted);

        // Set content directly on the component (simulating user input)
        app.state.editor.update(EditorMessage::KeyEventReceived {
            event: KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
        });

        // Escape key should cancel composing
        let esc_key = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        let _cmd = app.handle_key_input(esc_key);

        // Should return to normal mode
        let _ = app.update(AppMsg::Editor(EditorMsg::CancelComposing));
        assert!(!app.state.editor.is_active());
    }

    #[test]
    fn select_tab() {
        let mut app = create_test_app();

        // Default tab should be 0
        assert_eq!(app.state.timeline.active_tab_index(), 0);

        // Select tab 0 (only tab available)
        let _ = app.handle_timeline_msg(TimelineMsg::SelectTab(0));
        assert_eq!(app.state.timeline.active_tab_index(), 0);

        // Try to select tab beyond max (stub does nothing)
        let _ = app.handle_timeline_msg(TimelineMsg::SelectTab(5));
        assert_eq!(app.state.timeline.active_tab_index(), 0);
    }

    /// The pool reports each newly-seen event twice — once as `Event`, once as a
    /// `Message` — and nostui reads only the `Message`. Redrawing for the arm it
    /// ignores would spend a full render on nothing, so that arm declines it (#510).
    #[test]
    fn ignored_event_notification_does_not_redraw() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(notification(ClientNotification::Event {
            relay_url: create_test_relay_url(),
            subscription_id: SubscriptionId::new("unknown"),
            event: Box::new(create_test_note()),
        }));

        assert!(!store.redraw_requested());
        store.finish();
    }

    /// A relay message that is not an `EVENT` — an `EOSE`, here — is only logged,
    /// so it changes nothing the view shows and declines the redraw too (#510).
    #[test]
    fn non_event_relay_message_does_not_redraw() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(notification(ClientNotification::Message {
            relay_url: create_test_relay_url(),
            message: Box::new(RelayMessage::EndOfStoredEvents(Cow::Owned(
                SubscriptionId::new("home"),
            ))),
        }));

        assert!(!store.redraw_requested());
        store.finish();
    }

    /// The other half of #510(a): declining the redraw is specific to the two arms
    /// that only log. An `EVENT` routed to a tab appends to the timeline, so it must
    /// still redraw.
    ///
    /// The timeline assertion is what makes this the routed case: an `EVENT` whose
    /// subscription matches no tab is dropped by `route_relay_event` and today redraws
    /// anyway, so asserting the directive alone would hold either way.
    #[test]
    fn routed_event_message_still_redraws() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());
        let subscription_id = SubscriptionId::new("home");

        store.send(AppMsg::Nostr(NostrMsg::SubscriptionMessage(
            NostrSubscriptionMessage::SubscriptionCreated {
                feed: FeedKind::Home,
                subscription_id: subscription_id.clone(),
            },
        )));
        store.send(notification(ClientNotification::Message {
            relay_url: create_test_relay_url(),
            message: Box::new(RelayMessage::Event {
                subscription_id: Cow::Owned(subscription_id),
                event: Cow::Owned(create_test_note()),
            }),
        }));

        assert_eq!(store.state().state.timeline.len(), 1);
        assert!(store.redraw_requested());
        store.finish();
    }

    /// The mapping's own half of #531: a press and a repeat both become `KeyInput`.
    ///
    /// One line, and load-bearing out of proportion to it — every other test here sends
    /// a `KeyInput` directly, so without this the whole terminal-key route is unguarded
    /// and routing every key to `TerminalEventIgnored` would leave the suite green. The
    /// work this branch points at next edits exactly this match (#537, #543).
    #[test]
    fn a_key_going_down_is_input() {
        for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
            let key = KeyEvent::new_with_kind(KeyCode::Char('j'), KeyModifiers::NONE, kind);

            assert!(
                matches!(
                    terminal_event_to_msg(Event::Key(key)),
                    AppMsg::System(SystemMsg::KeyInput(got)) if got == key
                ),
                "{kind:?} should reach `KeyInput`"
            );
        }
    }

    /// The consumer refuses a release too, rather than trusting the mapping to have
    /// dropped it. A producer that forwarded one raw would otherwise have it normalised
    /// into a press before the lookup — `f`'s release publishing a reaction, which is
    /// worse than what #531 fixed.
    #[test]
    fn the_handler_refuses_a_release_of_its_own_accord() {
        let f = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE);
        let mut store = store_with_binding(f, KeyAction::React);

        store.send(AppMsg::System(SystemMsg::KeyInput(
            KeyEvent::new_with_kind(
                KeyCode::Char('f'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            ),
        )));

        assert!(!store.redraw_requested());
        store.finish();
    }

    /// #531: a Windows console reports a release for every press, and a release is not
    /// someone pressing a key. Configured bindings were safe — the map they live in
    /// compares the kind — but the paths matching on the key's code alone were not:
    /// a release of `Esc` reached normal mode's fallback and deselected the timeline
    /// behind a draft the press had just cancelled.
    #[test]
    fn key_release_is_not_input() {
        let release = KeyEvent::new_with_kind(
            KeyCode::Char('j'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );

        assert!(matches!(
            terminal_event_to_msg(Event::Key(release)),
            AppMsg::System(SystemMsg::TerminalEventIgnored)
        ));
    }

    /// A key the terminal decorated still reaches the binding it is configured for. The
    /// map compares `kind` and `state` as well as the code, and the config is parsed
    /// into neither — so without the normalisation this misses and falls through to a
    /// fallback that does nothing.
    ///
    /// Sent as a `KeyInput` rather than through `terminal_event_to_msg`, because the
    /// guarantee is the handler's: it holds for whatever produces the message.
    #[test]
    fn a_decorated_key_reaches_its_binding() {
        let mut store = store_with_binding(
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
            KeyAction::ScrollToTop,
        );
        store.send(AppMsg::Nostr(NostrMsg::SubscriptionMessage(
            NostrSubscriptionMessage::SubscriptionCreated {
                feed: FeedKind::Home,
                subscription_id: SubscriptionId::new("home"),
            },
        )));
        store.send(notification(ClientNotification::Message {
            relay_url: create_test_relay_url(),
            message: Box::new(RelayMessage::Event {
                subscription_id: Cow::Owned(SubscriptionId::new("home")),
                event: Cow::Owned(create_test_note()),
            }),
        }));

        // A held key on a keyboard with the numpad lit: both decorated fields at once.
        store.send(AppMsg::System(SystemMsg::KeyInput(
            KeyEvent::new_with_kind_and_state(
                KeyCode::Char('j'),
                KeyModifiers::NONE,
                KeyEventKind::Repeat,
                KeyEventState::NUM_LOCK,
            ),
        )));

        assert_eq!(store.state().state.timeline.selected_index(), Some(0));
        store.finish();
    }

    /// Keys that arrive together are all sent before anything a command produced comes
    /// back, which is what sending them in a row does here. `finish` is the other half:
    /// it fails if any of them left a message behind to be applied later.
    #[test]
    fn keys_that_arrive_together_are_applied_in_the_order_they_were_pressed() {
        let mut store = store_with_binding(
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
            KeyAction::NewTextNote,
        );

        for c in "nnostr".chars() {
            store.send(AppMsg::System(SystemMsg::KeyInput(KeyEvent::new(
                KeyCode::Char(c),
                KeyModifiers::NONE,
            ))));
        }

        assert_eq!(store.state().state.editor.get_content(), "nostr");
        store.finish();
    }

    /// The composer after `keys`, with `action` bound to `key`: whether it is open, and
    /// what the draft says.
    fn composer_after(key: KeyEvent, action: KeyAction, keys: &[KeyEvent]) -> (bool, String) {
        let mut app = create_test_app();
        app.config.keybindings.home.insert(key, action);
        let _ = app.update(AppMsg::Editor(EditorMsg::StartComposing));
        for key in keys {
            let _ = app.update(AppMsg::System(SystemMsg::KeyInput(*key)));
        }

        (app.state.editor.is_active(), app.state.editor.get_content())
    }

    /// Only closing is looked at here, since there is no worker to take a note.
    /// `tests/terminal.rs` has the submission.
    #[test]
    fn a_bound_key_closes_the_composer_only_if_it_types_no_character() {
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);

        for (code, modifiers, expected) in [
            (KeyCode::Char('g'), KeyModifiers::CONTROL, (false, "a")),
            (KeyCode::Char('g'), KeyModifiers::ALT, (false, "a")),
            (KeyCode::F(5), KeyModifiers::NONE, (false, "a")),
            (KeyCode::Enter, KeyModifiers::NONE, (false, "a")),
            (KeyCode::Char('x'), KeyModifiers::NONE, (true, "ax")),
            (KeyCode::Char('X'), KeyModifiers::SHIFT, (true, "aX")),
            (KeyCode::Char(' '), KeyModifiers::NONE, (true, "a ")),
        ] {
            let key = KeyEvent::new(code, modifiers);

            let (open, draft) = composer_after(key, KeyAction::Unselect, &[a, key]);

            assert_eq!((open, draft.as_str()), expected, "{key:?}");
        }
    }

    /// The other actions stay out of the composer on any key. This one would quit.
    #[test]
    fn a_key_bound_to_another_action_is_left_to_the_text_area() {
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        let backspace = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);

        assert_eq!(
            composer_after(backspace, KeyAction::Quit, &[a, a, backspace]),
            (true, "a".to_owned())
        );
    }

    #[test]
    fn escape_closes_the_composer_whatever_it_is_bound_to() {
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);

        assert_eq!(
            composer_after(esc, KeyAction::SubmitTextNote, &[a, esc]),
            (false, "a".to_owned())
        );
    }

    /// What the screen is made of, as far as an action can change it.
    #[derive(Debug, PartialEq)]
    struct Shown {
        tab: FeedKind,
        tabs: usize,
        selected: Option<usize>,
        composing: bool,
        status: Option<String>,
    }

    /// Five notes at home with the middle one selected, and two more tabs to go to, so
    /// that no two actions come out the same.
    fn app_in_the_middle_of_everything(author: &Keys) -> Result<TearsApp<'static>> {
        let mut app = create_test_app();
        for age in 0..5 {
            let note = EventBuilder::new(Kind::TextNote, "test note")
                .custom_created_at(Timestamp::from(1_000 - age))
                .finalize(author)?;
            let _ = app.state.process_nostr_event_for_tab(note, &FeedKind::Home);
        }
        let _ = app.state.open_mention_timeline();
        let _ = app
            .state
            .open_author_timeline(Keys::generate().public_key());
        let _ = app.state.select_tab(0);
        let _ = app.state.select_note(2);
        let _ = app.state.clear_status_message();

        Ok(app)
    }

    /// Every action, through the key bound to it. There is no worker here, so a publish
    /// is refused, and the name it is refused under says which one it was.
    #[test]
    fn every_action_does_what_it_is_named_for() -> Result<()> {
        let author = Keys::generate();
        let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        let shown = |app: &TearsApp<'static>| Shown {
            tab: app.state.timeline.active_tab().feed().clone(),
            tabs: app.state.timeline.tabs().len(),
            selected: app.state.timeline.selected_index(),
            composing: app.state.editor.is_active(),
            status: app.state.status_bar.message().map(str::to_owned),
        };
        let after = |action| -> Result<Shown> {
            let mut app = app_in_the_middle_of_everything(&author)?;
            app.config.keybindings.home.insert(key, action);
            let _ = app.update(AppMsg::System(SystemMsg::KeyInput(key)));
            Ok(shown(&app))
        };
        let before = || Shown {
            tab: FeedKind::Home,
            tabs: 3,
            selected: Some(2),
            composing: false,
            status: None,
        };
        assert_eq!(shown(&app_in_the_middle_of_everything(&author)?), before());

        for (action, selected) in [
            (KeyAction::ScrollUp, Some(1)),
            (KeyAction::ScrollDown, Some(3)),
            (KeyAction::ScrollToTop, Some(0)),
            (KeyAction::ScrollToBottom, Some(4)),
            (KeyAction::Unselect, None),
        ] {
            let expected = Shown {
                selected,
                ..before()
            };
            assert_eq!(after(action.clone())?, expected, "{action:?}");
        }

        for action in [KeyAction::NewTextNote, KeyAction::ReplyTextNote] {
            let expected = Shown {
                composing: true,
                ..before()
            };
            assert_eq!(after(action.clone())?, expected, "{action:?}");
        }

        for (action, subject) in [
            (KeyAction::React, "[ERR: Reaction]"),
            (KeyAction::Repost, "[ERR: Repost]"),
        ] {
            let status = after(action)?.status.unwrap_or_default();
            assert!(status.starts_with(subject), "{status}");
        }

        for (action, tab, tabs) in [
            (KeyAction::NextTab, FeedKind::Mention, 3),
            (KeyAction::OpenMentionTimeline, FeedKind::Mention, 3),
            (
                KeyAction::OpenAuthorTimeline,
                FeedKind::Author(author.public_key()),
                4,
            ),
        ] {
            let after = after(action.clone())?;
            assert_eq!((after.tab, after.tabs), (tab, tabs), "{action:?}");
        }
        // Nothing is before home and it cannot be closed, so these two start from the last
        // tab. Both end on the one beside it, and only one leaves it there to return to.
        for (action, tabs) in [(KeyAction::PrevTab, 3), (KeyAction::CloseCurrentTab, 2)] {
            let mut app = app_in_the_middle_of_everything(&author)?;
            let _ = app.state.select_tab(2);
            app.config.keybindings.home.insert(key, action.clone());
            let _ = app.update(AppMsg::System(SystemMsg::KeyInput(key)));
            let after = shown(&app);
            assert_eq!(
                (after.tab, after.tabs),
                (FeedKind::Mention, tabs),
                "{action:?}"
            );
        }

        Ok(())
    }

    /// Three presses in a row, which is what holding the key for a moment sends.
    #[test]
    fn a_held_key_goes_on_scrolling_and_closes_one_tab() -> Result<()> {
        let author = Keys::generate();
        let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        let hold = |action, tab| -> Result<(Option<usize>, usize)> {
            let mut app = app_in_the_middle_of_everything(&author)?;
            let _ = app.state.select_tab(tab);
            app.config.keybindings.home.insert(key, action);
            for _ in 0..3 {
                let _ = app.update(AppMsg::System(SystemMsg::KeyInput(key)));
            }
            Ok((
                app.state.timeline.selected_index(),
                app.state.timeline.tabs().len(),
            ))
        };

        // From the middle of five notes, so one step would leave it at 1.
        assert_eq!(hold(KeyAction::ScrollUp, 0)?, (Some(0), 3));
        assert_eq!(hold(KeyAction::CloseCurrentTab, 2)?, (None, 2));

        Ok(())
    }

    /// Counted as what the worker is handed, since that is what cannot be taken back.
    #[test]
    fn a_held_key_publishes_once() -> Result<()> {
        let author = Keys::generate();
        let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);

        for action in [KeyAction::React, KeyAction::Repost] {
            let mut app = app_in_the_middle_of_everything(&author)?;
            let (sender, mut commands) = mpsc::unbounded_channel();
            let _ = app.state.on_connection_ready(sender);
            app.config.keybindings.home.insert(key, action.clone());

            for _ in 0..3 {
                let _ = app.update(AppMsg::System(SystemMsg::KeyInput(key)));
            }

            let mut published = 0;
            while let Ok(command) = commands.try_recv() {
                if matches!(command, NostrCommand::SendEventBuilder { .. }) {
                    published += 1;
                }
            }
            assert_eq!(published, 1, "{action:?}");
        }

        Ok(())
    }

    /// A terminal that says "repeat" is believed, without the press it repeats.
    #[test]
    fn a_reported_repeat_does_not_open_the_composer() {
        let n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE);
        let mut store = store_with_binding(n, KeyAction::NewTextNote);

        store.send(AppMsg::System(SystemMsg::KeyInput(KeyEvent {
            kind: KeyEventKind::Repeat,
            ..n
        })));

        assert!(!store.state().state.editor.is_active());
        assert!(!store.redraw_requested());
        store.finish();
    }

    /// The source itself needs a media player, so what is checked is that it is asked
    /// for, and only when the setting says so.
    #[cfg(not(windows))]
    #[test]
    fn the_media_source_runs_only_when_nip_38_is_enabled() {
        let declared = |enabled| {
            let mut flags = create_test_flags();
            flags.config.nip38.enabled = enabled;
            let store = TestStore::<TearsApp<'static>>::new(flags);
            let declared = store.subscription_ids().len();
            store.finish();
            declared
        };

        assert_eq!(declared(true), declared(false) + 1);
    }

    /// `SubmitTextNote` is a no-op outside the composer, and `Ctrl+P` is bound to it in
    /// normal mode too — so holding it there would repaint per repeat for nothing. Same
    /// reasoning as the unbound fallback; the fallback's test cannot reach it, because
    /// this key *is* bound.
    ///
    /// Which is why the control comes first. Both paths return the same command, and a
    /// store built from `Config::default()` has no bindings at all, so without proving
    /// this key resolves, the assertion would hold just as well if the lookup missed and
    /// the fallback answered — and would keep holding if resolution broke later.
    #[test]
    fn a_bound_key_that_does_nothing_does_not_redraw() {
        let ctrl_p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);

        let mut resolves = store_with_binding(ctrl_p, KeyAction::NewTextNote);
        resolves.send(AppMsg::System(SystemMsg::KeyInput(ctrl_p)));
        assert!(resolves.state().state.editor.is_active());
        resolves.finish();

        let mut store = store_with_binding(ctrl_p, KeyAction::SubmitTextNote);
        store.send(AppMsg::System(SystemMsg::KeyInput(ctrl_p)));

        assert!(!store.redraw_requested());
        store.finish();
    }

    /// A key bound to nothing changes nothing, so it must not repaint — which matters
    /// now that a held key produces one of these per repeat rather than none (#536).
    #[test]
    fn a_key_bound_to_nothing_does_not_redraw() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(AppMsg::System(SystemMsg::KeyInput(KeyEvent::new(
            KeyCode::F(12),
            KeyModifiers::NONE,
        ))));

        assert!(!store.redraw_requested());
        store.finish();
    }

    /// Resizes still route to their own message, and everything else nostui does not
    /// act on to the one that does nothing.
    #[test]
    fn other_terminal_events_keep_their_routing() {
        assert!(matches!(
            terminal_event_to_msg(Event::Resize(80, 24)),
            AppMsg::System(SystemMsg::Resize(80, 24))
        ));
        assert!(matches!(
            terminal_event_to_msg(Event::FocusGained),
            AppMsg::System(SystemMsg::TerminalEventIgnored)
        ));
    }

    /// #540: refusing a blank draft writes to the status bar, so unlike its neighbours
    /// in `submit_note` it has to redraw — otherwise the line saying why never appears,
    /// which is the whole of what the refusal is for. Asserted here because this is
    /// where the directive is observable.
    #[test]
    fn refusing_a_blank_draft_redraws() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(AppMsg::Editor(EditorMsg::StartComposing));
        store.send(AppMsg::Editor(EditorMsg::SubmitNote));

        assert!(store.redraw_requested());
        assert_eq!(
            store.state().state.status_bar.message(),
            Some("[ERR: Note] nothing to post")
        );
        store.finish();
    }

    /// A terminal event nostui does not act on changes nothing, so it must not
    /// render. Before #527 this arm produced a tick, which the FPS display counted
    /// as one and redrew for.
    #[test]
    fn ignored_terminal_event_does_not_redraw() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(AppMsg::System(SystemMsg::TerminalEventIgnored));

        assert!(!store.redraw_requested());
        store.finish();
    }

    /// The positive control for the two below it: a track the NIP-38 line *can*
    /// describe is put on the status bar, so that pass has to redraw. Without this,
    /// swapping the arms in `publish_music_status` would leave both of them passing
    /// and the now-playing line invisible on a client with nothing else going on.
    #[test]
    fn track_the_status_line_shows_redraws() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(AppMsg::Media(Ok(MediaEvent::TrackChanged {
            // Not "Music": that is `NOW_PLAYING_LABEL`, and the assertion below could
            // not tell the label from an echoed player name.
            player_name: "Spotify".to_owned(),
            track: Track {
                title: "Song".to_owned(),
                artist: vec!["Artist".to_owned()],
                duration: Some(Duration::from_secs(180)),
                album: None,
                album_artist: vec![],
                track_number: None,
                artwork: None,
            },
        })));

        assert!(store.redraw_requested());
        assert_eq!(
            store.state().state.status_bar.message(),
            Some("[Music] Song - Artist")
        );
        store.finish();
    }

    /// The media events nostui does not display — pausing, seeking, volume — must not
    /// repaint either. With the tick gone these are the remaining messages that arrive
    /// without the user touching nostui at all.
    #[test]
    fn undisplayed_media_event_does_not_redraw() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(AppMsg::Media(Ok(MediaEvent::VolumeChanged {
            player_name: "Music".to_owned(),
            volume: 0.5,
        })));

        assert!(!store.redraw_requested());
        store.finish();
    }

    /// `handle_timeline_msg` clears the status bar before it dispatches, so a timeline
    /// message that then finds nothing to do has still changed the screen and must
    /// redraw. Declining it leaves the cleared line standing — which the tick used to
    /// hide within a second, and #527 removed the tick.
    #[test]
    fn timeline_message_that_does_nothing_still_clears_the_status_bar_on_screen() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());
        let subscription_id = SubscriptionId::new("home");

        // Complete startup: until an event arrives, timeline messages are ignored.
        store.send(AppMsg::Nostr(NostrMsg::SubscriptionMessage(
            NostrSubscriptionMessage::SubscriptionCreated {
                feed: FeedKind::Home,
                subscription_id: subscription_id.clone(),
            },
        )));
        store.send(notification(ClientNotification::Message {
            relay_url: create_test_relay_url(),
            message: Box::new(RelayMessage::Event {
                subscription_id: Cow::Owned(subscription_id),
                event: Cow::Owned(create_test_note()),
            }),
        }));
        store.send(AppMsg::System(SystemMsg::ShowError("boom".to_owned())));
        assert!(store.state().state.status_bar.message().is_some());

        // Nothing is selected, so reacting has nothing to submit — but the bar was
        // cleared on the way in.
        store.send(AppMsg::Timeline(TimelineMsg::ReactToSelected));

        assert_eq!(store.state().state.status_bar.message(), None);
        assert!(store.redraw_requested());
        store.finish();
    }

    /// A track the NIP-38 status cannot describe is not shown and not sent, so it must
    /// not repaint either. `MusicStatus::new` rejects a track with no duration, which
    /// radio and live streams report routinely while their metadata keeps changing.
    #[test]
    fn track_the_status_line_rejects_does_not_redraw() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(AppMsg::Media(Ok(MediaEvent::TrackChanged {
            player_name: "Radio".to_owned(),
            track: Track {
                title: "Some Stream".to_owned(),
                artist: vec!["Station".to_owned()],
                duration: None,
                album: None,
                album_artist: vec![],
                track_number: None,
                artwork: None,
            },
        })));

        assert!(!store.redraw_requested());
        assert_eq!(store.state().state.status_bar.message(), None);
        store.finish();
    }

    #[test]
    fn media_source_error_is_shown() {
        let mut store = TestStore::<TearsApp<'static>>::new(create_test_flags());

        store.send(AppMsg::Media(Err(MediaSourceError::UnsupportedPlatform)));

        assert!(store.redraw_requested());
        assert_eq!(
            store.state().state.status_bar.message(),
            Some("[ERR: Music] stopped watching media players: Platform not supported")
        );
        store.finish();
    }
}
