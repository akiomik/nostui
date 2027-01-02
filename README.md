# nostui

[![crates.io](https://img.shields.io/crates/v/nostui.svg)](https://crates.io/crates/nostui)
[![CI](https://github.com/akiomik/nostui/workflows/CI/badge.svg)](https://github.com/akiomik/nostui/actions)
[![codecov](https://codecov.io/gh/akiomik/nostui/graph/badge.svg?token=76W0IZOMYM)](https://codecov.io/gh/akiomik/nostui)

A TUI client for [Nostr](https://nostr.com)

![screenshot](screenshot.gif)

## Current Features

- Timeline
- Mention timeline
- Post, reply, react and repost
- Open per-user timelines as tabs
- Broadcast the currently playing track as a music status (NIP-38)

## Getting Started

Download binaries from the [release](https://github.com/akiomik/nostui/releases/latest) page.

Or, install manually via `crates.io`:

```shell
cargo install nostui
```

On NetBSD, a package is available from the official repositories. To install it, simply run:

```shell
pkgin install nostui
```

The crate is there to install nostui from. Using it as a library is not supported, and
its Rust API can change in any release.

## Setup

> [!NOTE]
> Other extensions supported are `.json5`, `.yaml`, `.yml`, `.toml` and `.ini`.
> If there is more than one file, they are combined, and where two set the same thing
> the later of `.json5`, `.json`, `.yml`, `.yaml`, `.toml` and `.ini` wins.

1. Create a `config.json` to the following path:

- Linux: `~/.config/nostui/config.json`
- Windows: `%LOCALAPPDATA%\0m1\nostui\config\config.json`
- macOS: `~/Library/Application Support/io.0m1.nostui/config.json`

2. Add your key to the `config.json`:

```json
{
    "key": "nsec1...",
    "relays": ["wss://nos.lol"]
}
```

`key` takes an `npub...` instead for read-only mode, and `relays` is optional —
without it nostui uses its own list.

`privatekey`, the name v0.1.1 used for `key`, is deprecated. It still works in 0.2.x and
will be removed in 0.3.0, so rename it to `key`.

`"nip-38": { "enabled": true }` is another key you can add. It broadcasts
whatever you are playing as a NIP-38 status, to the relays above, where anyone
can read it. It is off unless you write it.

Every example here is JSON, and each is one object: keys from more than one go
together inside a single pair of braces rather than one block after another.
Comments belong to `config.json5`, which is read as JSON5 — `config.json` is read
as JSON, which has none.

### Checking your configuration in an editor

nostui has a [JSON Schema](.config/config.schema.json), with which an editor can
complete the names in your configuration and point out the ones it does not know. To
use it, add `$schema` with the version of nostui you have:

```json
{
    "$schema": "https://raw.githubusercontent.com/akiomik/nostui/v0.2.1/.config/config.schema.json",
    "key": "nsec1..."
}
```

It is optional, and nostui itself does not read it. An editor may ask before it
downloads the schema.

## Usage

### Commands

```shell
nostui

Options:
  -h, --help     Print help
  -V, --version  Print version
```

### Default Keybindings

| Keybinding            | Description                         |
| --------------------- | ----------------------------------- |
| `k` `up`              | Scroll up                           |
| `j` `down`            | Scroll down (load more at bottom)   |
| `home` `g`            | Scroll to top                       |
| `end` `Shift-g`       | Scroll to bottom                    |
| `esc`                 | Unselect, clear an error, or cancel |
| `n`                   | New text note                       |
| `Ctrl-p`              | Submit text note                    |
| `r`                   | Reply to the selected note          |
| `f`                   | Send reaction                       |
| `t`                   | Repost                              |
| `i`                   | Open the author's timeline as a tab |
| `m`                   | Open the mention timeline as a tab  |
| `h` `left`            | Switch to the previous tab          |
| `l` `right`           | Switch to the next tab              |
| `Ctrl-w`              | Close the current tab               |
| `q` `Ctrl-c` `Ctrl-d` | Quit                                |

### Customizing Keybindings

You can override or add keybindings in your config file under `keybindings.Home`. Your settings are merged on top of the defaults, so you only need to list the keys you want to change.

```json
{
    "keybindings": {
        "Home": {
            "<Ctrl-r>": "Repost",
            "<t>": "ScrollToTop"
        }
    }
}
```

The first of those binds another key to an action; the second rebinds one the
defaults already use.

Each key is written between `<` and `>`. Modifiers are joined with `-` (e.g. `<Ctrl-p>`, `<Shift-g>`, `<Alt-Enter>`). Special keys such as `up`, `down`, `home`, `end`, `esc`, `enter`, `tab` and `space` are also supported. A binding is a single key: a sequence such as `<z><x>` is not supported, and stops nostui from starting.

> [!NOTE]
> Because your settings are merged on top of the defaults, default keybindings cannot be removed. You can only add new keys or rebind a key to a different action.

While the input form is open, keys go to the text. Only `SubmitTextNote` and
`Unselect` work there, on keys that do not type a character, and `Ctrl-p` and `esc`
always submit and close it. Closing it keeps the draft: it is there the next time you
open the form, for a note or a reply, until you submit it or quit nostui.

A note or reply that no relay confirmed comes back too, with the error in the status
bar. `NewTextNote` opens it to send again, still as the reply it was, and so does
`ReplyTextNote` on the note it answers. Sending it unchanged does not post it twice,
even if a relay had taken it after all. Empty it to throw it away.

The following actions are available:

| Action             | Description                          |
| ------------------ | ------------------------------------ |
| `ScrollUp`         | Scroll up                            |
| `ScrollDown`       | Scroll down (load more at bottom)    |
| `ScrollToTop`      | Scroll to top                        |
| `ScrollToBottom`   | Scroll to bottom                     |
| `Unselect`         | Unselect the selected note, or close the input form |
| `NewTextNote`      | Show the text note input form        |
| `ReplyTextNote`    | Reply to the selected note           |
| `SubmitTextNote`   | Submit the text note on input form   |
| `React`            | Send a reaction to the selected note |
| `Repost`           | Repost the selected note             |
| `OpenAuthorTimeline` | Open the author's timeline as a tab |
| `OpenMentionTimeline` | Open the mention timeline as a tab   |
| `CloseCurrentTab`  | Close the current tab                |
| `PrevTab`          | Switch to the previous tab           |
| `NextTab`          | Switch to the next tab               |
| `Quit`             | Quit the application                 |

## Changelog

[CHANGELOG.md](CHANGELOG.md) has what changed in each release, and
[docs/MIGRATION_GUIDE.md](docs/MIGRATION_GUIDE.md) what an upgrade needs from you.

## Architecture

For how the codebase is organised — the layers, their dependency direction, and
the contracts between them — see [docs/architecture.md](docs/architecture.md).

## Design

The decisions that changes are judged by, such as how releases treat breaking changes,
are in [DESIGN.md](DESIGN.md).

## Contributing

Conventions the tooling does not check — commit messages, how tests are named
and what they have to prove, the local checks before pushing — are in
[CONTRIBUTING.md](CONTRIBUTING.md).
