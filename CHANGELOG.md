# Changelog

What changed in nostui for someone who runs it. Every release from 0.2.0 on is
here; the [release pages][releases] are the record of 0.1.0 and 0.1.1.

The format is [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). An entry
that opens with **Breaking** can need something from you when you upgrade, and the
[migration guide](docs/MIGRATION_GUIDE.md) says what.

## [Unreleased]

### Added

- The line with your name says when relays are not connected, and how many are, for as
  long as it is so. A connection that breaks without being closed can take up to two
  minutes to be noticed

### Changed

- An error in the status bar stays until you press `esc` or send something again. It used
  to go at the next key, or under the next message, and could be gone before it was read.
  When there have been several, it says how many
- The track you are playing is shown as `[Playing]` rather than `[Music]`, and the line
  goes while the track is paused and when it is over

### Fixed

- A tab opened, or older notes asked for, while a relay was not connected are loaded from
  it once it is back. That relay used to be left out until nostui was restarted, and with
  no other the tab said "loading..." for good
- "loading..." and "loading more..." end once the relays have answered, also when they have
  nothing. An account with no notes used to be left at "loading...", with the keys for the
  timeline and the tabs doing nothing. If every relay refuses to send the notes, the status
  bar says so, and why

## [0.2.1] - 2027-01-02

### Fixed

- A note or reply that no relay confirmed is kept, and `n` opens it to send again, a
  reply still as the reply it was. Sending it unchanged does not post it twice, even if
  a relay had taken it after all
- A relay that is slow to answer a note, reply, reaction or repost no longer stops the
  timeline, the tabs and everything else until it does
- The home timeline shows the people you follow even if no relay could be reached in the
  first ten seconds. It used to show only your own notes until nostui was restarted
- An error about a missing or invalid `key` names the files it was looked for in, and
  says so when `config.ini` holds JSON
- An error about a log that cannot be written names the log, and comes after any error
  about the configuration

## [0.2.0] - 2027-01-02

### Added

- `i` opens the selected author's timeline in a tab and `m` opens your mentions
  in one. `h`, `l` and the left and right arrow keys switch tabs, and `Ctrl-w`
  closes the current one
- Scrolling down past the last note loads older ones. The home timeline used to
  reach back five minutes from when nostui started and no further
- `key` in the configuration, which takes an `npub` as well as an `nsec`. With
  an `npub`, nostui is read-only. When `key` is set, `privatekey` is not used
- **Breaking:** `config.yml` is read as well as `config.yaml`, which overrides it
- `nip-38` in the configuration, which broadcasts the track you are playing as
  your music status. It is off unless you turn it on. When nostui cannot tell
  what is playing it tries again, and the status bar says so once it gives up
- A JSON Schema of the configuration. Name it in `$schema`, and an editor can
  complete your settings and point out names nostui does not know
- A reply names the people it mentions, rather than showing only the ID of the
  note it answers
- A note shows the client it was posted from, when it says

### Changed

- **Breaking:** the Linux binaries for arm64 and i686 can need up to glibc 2.35,
  where those of v0.1.1 needed 2.18. The x86_64 one needs at most 2.35, down
  from 2.39
- **Breaking:** building from source needs Rust 1.88
- **Breaking:** `--version` prints the version alone on its first line, without
  the commit that v0.1.1 appended
- **Breaking:** `Ctrl-c` and `Ctrl-d` no longer quit while you are writing a
  note. Close it with `Esc` first
- **Breaking:** a key that types a character, such as `<x>`, no longer submits a
  note when it is bound to `SubmitTextNote`. It types that character
- **Breaking:** a keybinding that cannot work stops nostui from starting, with an
  error that names it. That includes a sequence of keys such as `<z><x>`, which
  v0.1.1 ran when the keys arrived close enough together
- **Breaking:** a configuration file that exists and cannot be read stops nostui
  from starting, rather than being skipped
- **Breaking:** a blank `NOSTUI_CONFIG` or `NOSTUI_DATA` counts as unset, rather
  than as the working directory
- Your own notes are in the home timeline whether or not you follow yourself
- Starting without a configuration file says where to create one and what to put
  in it

### Deprecated

- `privatekey` in the configuration. It will be removed in 0.3.0: rename it to
  `key`. nostui says so on the screen until you do
- Keybindings to `Suspend`, `Tick`, `Render`, `Resume`, `Refresh` or `Help`. The
  key does nothing, and nostui says on the screen which bindings to delete. From
  0.3.0 they stop nostui from starting

### Removed

- **Breaking:** the `Suspend` action, and `Ctrl-z`, which was bound to it
- **Breaking:** `-t` / `--tick-rate` and `-f` / `--frame-rate`. nostui now draws
  when something changes rather than at a fixed rate
- `styles` in the configuration, which never changed what nostui draws. It is
  ignored, with a warning in the log until 0.3.0
- The row at the top of the screen that counted ticks and frames per second

### Fixed

- Typing a letter bound to an action no longer runs the action while you are
  writing a note. `q` quit nostui, and `n` turned a reply into a new note
- The status bar says a note, reply, reaction or repost was sent only once a
  relay has accepted it, and gives the reason when none did. It used to say so at
  once, whatever happened next
- Holding `f` or `t` sends one reaction or repost, rather than one each time the key
  repeats. Until nostui is restarted, a note gets no second one unless the first failed
- A note holding nothing but spaces or blank lines is no longer published
- The selection stays on the same note when an older one arrives
- The home timeline no longer stays empty and `loading...` when a relay answers
  faster than nostui starts listening
- nostui no longer keeps a CPU core busy while it has nothing to do

### Security

- nostui refuses a relay whose certificate was issued through one of the eight
  eMudhra intermediate authorities whose
  [private keys were compromised](https://emudhra.we-have-a-problem.com/). The
  v0.1.1 binaries accept one, so whoever holds such a key can pass for any relay

[unreleased]: https://github.com/akiomik/nostui/compare/v0.2.1...HEAD
[0.2.1]: https://github.com/akiomik/nostui/releases/tag/v0.2.1
[0.2.0]: https://github.com/akiomik/nostui/releases/tag/v0.2.0
[releases]: https://github.com/akiomik/nostui/releases
