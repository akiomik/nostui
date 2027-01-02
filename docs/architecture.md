# Architecture

This document describes how `nostui` is structured: the layers, the direction
in which they may depend on each other, and the contracts that connect them.

`nostui` is a TUI built on [The Elm Architecture](https://guide.elm-lang.org/architecture/)
(via the [`tears`](https://crates.io/crates/tears) framework) over the
[`nostr-sdk`](https://crates.io/crates/nostr-sdk). The codebase is organised
into layers under `src/`, each a top-level module declared in `lib.rs`.

## Layers at a glance

| Layer (`src/…`) | Role | May depend on |
| --- | --- | --- |
| `domain` | Pure Nostr/business logic. No I/O, no UI, no framework. | (nothing internal) |
| `model` | Component state (the TEA "Model" pieces) and the gateway contract. | `domain` |
| `application` | Use-case layer: the aggregate `AppState`, the message vocabulary, and configuration. | `domain`, `model`, `utils` |
| `infrastructure` | Outward adapters: CLI, signer, and the Nostr subscription/I/O worker. | `domain`, `model`, `utils` |
| `presentation` | Views: widgets and components that render `AppState`. | `domain`, `model`, `application` |
| `runtime` | The TEA driver / imperative shell (`TearsApp`): bootstrap, update dispatch, subscriptions, input→message. | everything below |
| `utils` | Neutral leaf helpers (logging, panic, paths). | (nothing internal) |

`main.rs` is the binary entry point: it parses the CLI, loads `Config`, builds
the Nostr client, and hands an `InitFlags` to the `runtime`. It also takes the
terminal over and restores it on every path out, which the `runtime` cannot do
for the paths that fail before it starts.

## The dependency rule

> Dependencies point **inward / downward**. An outer layer may depend on an
> inner layer; an inner layer must never depend on an outer one.

Ordering from innermost to outermost:

```
domain  <  model  <  application  <  { presentation, infrastructure }  <  runtime
```

The `<` is a layering convenience, not a claim that every outer layer calls the
one directly inside it. In particular `infrastructure` does **not** depend on
`application`: they are siblings that communicate through the `model`-owned
gateway contract (see [Contracts](#contracts)), not a linear caller/callee pair.

`utils` is a neutral leaf with no internal dependencies; any inner layer **may**
use it. The graph below draws only the edges that exist today
(`application` / `infrastructure` → `utils`); the permission is broader than the
current usage.

```mermaid
flowchart TD
    runtime["runtime<br/>(TEA driver / shell)"]
    presentation["presentation<br/>(views)"]
    infrastructure["infrastructure<br/>(I/O adapters)"]
    application["application<br/>(use cases / AppState)"]
    model["model<br/>(component state)"]
    domain["domain<br/>(pure logic)"]
    utils["utils<br/>(neutral leaf)"]

    runtime --> application
    runtime --> presentation
    runtime --> infrastructure
    runtime --> model

    presentation --> application
    presentation --> model
    presentation --> domain

    infrastructure --> model
    infrastructure --> domain
    infrastructure --> utils

    application --> model
    application --> domain
    application --> utils

    model --> domain
```

The graph is **acyclic**. In particular:

- `application` does **not** depend on `infrastructure` or `presentation`
  (the outer adapters). Where an inner layer would otherwise need an outer one,
  the dependency is inverted through a contract owned by the inner layer
  (see [Contracts](#contracts)).
- `presentation -> application` is intentional and correct: it is the TEA
  `view(model)` relationship — views read the Model, they never mutate it.

### Checking the rule

A quick audit of cross-layer references (grouped `use` imports included):

```sh
for layer in domain model application infrastructure presentation runtime utils; do
  echo "### from $layer"
  grep -rhoE '\b(domain|model|application|infrastructure|presentation|runtime|utils)::' \
    "src/$layer" "src/$layer.rs" 2>/dev/null \
    | sed -E 's/:://' | sort | uniq -c | grep -vE " $layer$"
done
```

Anything that makes an inner layer reference an outer one is a regression.

This grep is a best-effort heuristic, not a proof: it keys on path-qualified
references (`outer::`), so it misses a violation that `use`-imports a name and
then uses it unqualified, as well as re-exports and aliases. For a hard
guarantee, complement it with a dependency lint (e.g. `cargo-modules`).

## Layers in detail

### `domain` — pure logic

Nostr- and text-domain logic with no dependency on any framework, I/O, or UI
concept. Key modules/types:

- `domain::nostr` — `Profile`, `SortableEventId`, `FeedKind` (which feed a
  timeline displays: `Home` / `Author(pubkey)`), NIP helpers (`nip10`
  `ReplyTagsBuilder`, `nip27`, `nip38` `MusicStatus`), and `feed_filter`
  (pure functions that build subscription filters).
- `domain::collections` — `EventSet`.
- `domain::text` — `wrap_text`, `truncate_text`, `shorten_npub`.

**Invariant:** `domain` is free of UI concepts. `FeedKind` captures *which feed*
(a domain concept), but the layer knows nothing of "tabs" (a UI notion):
`domain::nostr::feed_filter` stays parametric and takes concrete inputs
(pubkeys, timestamps); the infrastructure adapter maps a `FeedKind` to the
appropriate filter. This keeps the filter rules pure and unit-testable.

The layer's only external dependencies are data/protocol crates — `nostr_sdk`
and, in `nip38`, the `nowhear::Track` value type — never a UI, I/O, or framework
crate. `nowhear::Track` is consumed as a plain value to build a `MusicStatus`;
the media source that produces it lives in `infrastructure`.

### `model` — component state

The TEA "Model" broken into components, each with its own message type and a
side-effect-free `update`. Key modules/types:

- `model::timeline` — `Timeline` and its `TimelineTab` (the UI surface that
  displays a `domain::nostr::FeedKind`), plus child components `selection`,
  `pagination`, `text_note`.
- `model::editor` — the compose/reply buffer. It wraps `tui_textarea::TextArea`,
  which fuses edit state with rendering and owns the undo/redo history, so this
  is the **one `model` component coupled to UI/input crates** (`tui_textarea`,
  `ratatui::widgets`, and `crossterm` key events). Splitting state from view was
  attempted and abandoned: faithfully reconstructing the `TextArea` (history
  included) would mean replaying every keystroke on each render, so the coupling
  is a deliberate, contained exception rather than a layering bug.
- `model::status_bar` — the message line. A writer says what its line is about and how
  much it matters (`Standing`), and the bar decides whether it is shown: nobody looks
  at what is there first. A failure stays until it is dismissed.
- `model::now_playing` — the track of each media player, and which of them to name.
- `model::nostr` — connection state: tracks the per-feed subscriptions, how many
  relays are connected, and whether the worker is ready. It does **not** hold the command sender (the
  application does); its `update` reports an `Option<NostrOutcome>` instead of
  sending.
- `model::nostr_gateway` — the **Nostr gateway contract** (see below).

**Invariant:** `model::update` methods are side-effect free. They mutate state
and, when the application must act, **report an outcome** rather than issuing an
effect. `TimelineTab::update` / `Timeline::update` return
`Option<TimelineOutcome>` (`Some(LoadMoreRequested)` or `None`), and
`Nostr::update` returns `Option<NostrOutcome>` (`Some(Send(NostrCommand))` or
`None`); the outcome enums hold only real follow-ups, with absence modelled by
`Option`. The `update` methods are `#[must_use]`, so the application cannot
silently drop an outcome. `status_bar` is likewise pure; `editor`'s
`update` is side-effect free too, but it is the one component coupled to UI/input
crates (see above).

### `application` — use cases

The application/use-case layer. It owns the aggregate state and the message
vocabulary, and orchestrates effects. Key modules/types:

- `application::state` — `AppState`, the aggregate Model. Its command methods
  (`scroll_down`, `react_to_selected`, `load_more_timeline`, …) are the
  use cases; they coordinate sub-models, dispatch outcomes to the gateway (it
  owns the command sender), and return `Command<AppMsg>`. Also `Startup` and
  `UserState`.
- `application::message` — `AppMsg` and its groups (`SystemMsg`, `TimelineMsg`,
  `EditorMsg`, `NostrMsg`). The message contract for the whole app.
- `application::config` — `Config` (loaded from files), the `Identity` nostui runs as,
  and the UI config value types `keybindings` (`KeyBindings`, `Action`), consumed by
  `runtime` for input resolution. A configuration's `styles` is ignored with a warning,
  and `presentation` hardcodes its `ratatui` styles.

### `infrastructure` — I/O adapters

Outward adapters to the OS and network. Key modules/types:

- `infrastructure::cli` — `Cli` argument parsing.
- `infrastructure::nostr` — `PublicKeySigner`.
- `infrastructure::subscription` — `NostrEvents` (the Nostr subscription/command
  worker) and `MediaEvents`. `NostrEvents` **implements** the gateway contract:
  it consumes `NostrCommand` and emits `model::nostr_gateway::Message`. It keeps the
  subscriptions nostui wants, and subscribes to what a relay is missing whenever that
  relay is reached: nostr-sdk forgets one asked for while the relay was down.

**Invariant:** infrastructure depends inward (on `model`/`domain`) only. It never
defines types that inner layers must import; instead it depends on the contracts
they own.

### `presentation` — views

Stateless rendering. Key modules/types:

- `presentation::components` — `Components`, `HomeComponent`, `HomeListComponent`
  (own the render entry points; read `AppState`).
- `presentation::widgets` — reusable widgets (`TextNoteWidget`, `TabBarWidget`,
  `StatusBarWidget`, `EditorWidget`, …).

**Invariant:** views are read-only over `AppState`. They produce no state
mutations and emit no effects.

### `runtime` — TEA driver

`runtime::TearsApp` implements `tears::Application`. It is the imperative shell /
composition driver and the only place that bridges the framework:

- `new` bootstraps `AppState` and components from `InitFlags`.
- `update` routes an `AppMsg` to the matching `AppState` use case.
- `subscriptions` wires `NostrEvents`, terminal events, media, and OS signals.
  All of them are event-driven: nostui declares no periodic source, so an idle
  application runs no update passes.

  That also decides when a subscription that ended is restarted. tears marks the
  declared set dirty on any pass where `update` ran and re-admits whatever is
  declared but not running (`kernel/pass.rs`); a source that merely *finishes*
  marks nothing by itself, and `reconcile` skips a run whose exit has not been
  reflected yet. So a restart takes a message from somewhere else, and may take
  more than one.

  No source relies on that. `NostrEvents` ends only when its command channel
  closes, which `close_connection` does at quit, or on a
  `ClientNotification::Shutdown` that nostui never asks for. A panic in it ends the
  process, in the hook `utils::panic` installs, so there is no application left
  without its worker. `MediaEvents` can
  fail at any time, so it retries by itself, with growing delays and a limit, and
  once it has given up it stays silent rather than ending: ending would hand the
  decision back to tears, which has neither.
- `instances` reports nothing, since no reducer is composed here.
- `view` renders the components against `&AppState`.
- input handling maps key events to a configured `Action` and then to an `AppMsg`.

## Contracts

These are the seams that keep the dependency graph acyclic.

### Nostr gateway (Dependency Inversion)

The protocol between the app and the network worker lives in **`model`**, the
inner layer, so that `infrastructure` (the adapter) depends inward on it instead
of the app depending outward on infrastructure.

- `model::nostr_gateway::NostrCommand` — commands sent to the worker
  (subscribe, load more, send event, …).
- `model::nostr_gateway::Message` — messages emitted back (relay notifications,
  `Ready { sender }`, errors, subscription created).
- `model::nostr_gateway::CommandError` — command failures.

```mermaid
flowchart LR
    subgraph model
      gw["nostr_gateway<br/>NostrCommand · Message · CommandError"]
      mnostr["nostr<br/>(subscription state)"]
    end
    app["application::state<br/>(holds command sender)"]
    infra["infrastructure::subscription::nostr<br/>NostrEvents"]

    app -->|update → NostrOutcome| mnostr
    app -->|sends NostrCommand| gw
    infra -->|implements: consumes NostrCommand, emits Message| gw
```

It lives in `model` for two reasons. **Why not `domain`:** it carries the
`tokio` command channel (`Message::Ready { sender }`) and relay-lifecycle
commands (`AddRelay`, `Shutdown`) — async-runtime and I/O concerns the domain
layer is kept free of. **Why not `application`:** `infrastructure` (the adapter)
depends only on `model`, `domain`, and `utils`, never on `application`; placing
the contract there would force the very `infrastructure -> application` edge the
dependency rule forbids. With `domain` ruled out (I/O concerns) and `utils` a
neutral leaf that may not reference `FeedKind`, `model` — already a dependency of
`infrastructure` and free to carry I/O concerns — is the only inner layer that
fits. Its feed identity comes from `domain::nostr::FeedKind`, a downward
dependency.

### Error reporting (worker → UI)

Command failures travel back through the same gateway contract and surface in
the status bar, with no inward layer reaching outward:

1. The worker (`infrastructure::subscription::nostr::NostrEvents`) fails to run a
   `NostrCommand` and emits `model::nostr_gateway::Message::Error { error }`,
   where `error` is a `CommandError` (e.g. `SendEventFailed`,
   `ConnectRelayFailed`).
2. `runtime` receives it in `handle_nostr_subscription_message` and calls the
   use case `AppState::notify_subscription_error(error)`.
3. That use case writes a line of `Standing::Failure` to `model::status_bar`,
   labelled `Nostr`.
4. `presentation`'s `StatusBarWidget` renders it on the next frame.

Relay shutdown follows the same shape via `RelayPoolNotification::Shutdown` →
`AppState::notify_subscription_shutdown`. System-level errors raised inside the
application use `AppState::show_error`, which writes to the same status bar.

What goes on, rather than happens once, is not said there, since the next message
replaces it. A relay that is not connected is state: the worker counts them in
`Message::ConnectionsChanged`, `model::nostr` holds the count, and the line with the
user's name shows it for as long as it is so.

### Outcome reporting (model → application)

`model` never issues effects. When a state transition requires an effect, the
`update` returns an outcome and the application acts on it:

```rust
// application::state
pub fn scroll_down(&mut self) -> Command<AppMsg> {
    match self.timeline.update(TimelineMessage::NextItemSelected) {
        Some(TimelineOutcome::LoadMoreRequested) => self.load_more_timeline(),
        None => Command::none(),
    }
}
```

The Nostr gateway works the same way: `Nostr::update` returns an
`Option<NostrOutcome>`, and the application — which owns the command sender —
performs the send:

```rust
// application::state
let outcome = self.nostr.update(NostrMessage::HistoryRequested { feed, since });
self.dispatch_nostr(outcome); // sends NostrCommand::LoadMore on the owned sender
```

### Messages

`application::message::AppMsg` is the single message vocabulary. The `runtime`
translates external input (keys → `Action` → `AppMsg`, subscription events →
`AppMsg`) and feeds it to `AppState`; sub-models keep their own private message
enums and are driven by `AppState`, not by `AppMsg` directly.

`runtime` is the sole entry point for outside input, but the translation is
sometimes a thin wrapper rather than a full conversion: `KeyInput` /
`ProcessTextAreaInput` carry a raw `crossterm::KeyEvent` (text editing needs the
unmapped key for the `editor`'s `TextArea`), and `Media` carries a raw `nowhear`
result. For these payloads `application` is knowingly coupled to `crossterm` /
`nowhear`.

### Configuration

`application::config::Config` aggregates all settings — relays, NIP-38 and
`KeyBindings` — and loads/merges them from config files. `main.rs` calls
`Config::new` at startup, which also answers the `Identity` to sign in as, so the
secret key is not kept in the `Config` that `runtime` holds. `runtime` reads
`config.keybindings` to resolve input.

What an older configuration holds and nostui no longer uses (`styles`, retired
action names) is ignored with a warning in the log. What would be misread is an
error that names the setting and, where it can, the file.

## End-to-end flow

```mermaid
sequenceDiagram
    participant Ext as Terminal / Relays
    participant RT as runtime (TearsApp)
    participant ST as application::AppState
    participant MD as model
    participant IN as infrastructure (NostrEvents)

    Ext->>RT: key / subscription event
    RT->>RT: map to AppMsg (Action, etc.)
    RT->>ST: call use case (e.g. scroll_down)
    ST->>MD: timeline update → TimelineOutcome
    ST->>MD: nostr update → NostrOutcome
    ST->>IN: NostrCommand (via owned gateway sender)
    IN-->>RT: gateway Message (subscription)
    ST-->>RT: Command<AppMsg>
    RT->>ST: view reads &AppState
    RT->>Ext: render frame
```

> [!NOTE]
> The `ST ->> IN` arrow (`NostrCommand`) is a **channel send**, not a direct
> call. `application` has no compile-time dependency on `infrastructure`: it
> drives `model::nostr` via `update`, gets a `NostrOutcome`, and sends the
> command on the gateway sender it owns. The sequence shows message flow, not
> import direction.

## Design principles

1. **Dependencies point inward.** Outer adapters depend on inner layers; never
   the reverse. Invert via inner-owned contracts when needed.
2. **`domain` is pure.** No framework, I/O, UI, or model concepts.
3. **`model` is side-effect free.** Component `update`s mutate state and report
   outcomes (`TimelineOutcome`, `NostrOutcome`) for the application to act on;
   the application owns all effects, including the Nostr command sender.
4. **One message vocabulary.** `AppMsg` is defined in `application`; only the
   `runtime` translates the outside world into it (sometimes as a thin wrapper
   around a raw `crossterm` / `nowhear` value — see Messages).
5. **Views are read-only.** `presentation` renders `AppState` and nothing more.
6. **`runtime` is the only shell.** Framework *driver* concerns — composition,
   subscriptions, the `tears::Application` impl — live only here. One framework
   type crosses inward by design: `application` use cases return
   `Command<AppMsg>` (the `tears` effect type), the sanctioned seam between use
   case and shell. Otherwise inner layers stay framework-light and testable,
   with `model::editor` (UI-coupled via `tui_textarea`) the one documented
   exception.
