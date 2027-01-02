# Changelog

What changed in nostui for someone who runs it. Every release from 0.2.0 on is
here; the [release pages][releases] are the record of 0.1.0 and 0.1.1.

The format is [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). An entry
that opens with **Breaking** can need something from you when you upgrade, and the
[migration guide](docs/MIGRATION_GUIDE.md) says what.

## [Unreleased]

### Added

- `i` opens the selected author's timeline in a tab and `m` opens your mentions
  in one. `h`, `l` and the left and right arrow keys switch tabs, and `Ctrl-w`
  closes the current one
- Scrolling down past the last note loads older ones. The home timeline used to
  reach back five minutes from when nostui started and no further
- `key` in the configuration, which takes an `npub` as well as an `nsec`. With
  an `npub`, nostui is read-only
- `nip-38` in the configuration, which broadcasts the track you are playing as
  your music status. It is off unless you turn it on. When nostui cannot tell
  what is playing it tries again, and the status bar says so once it gives up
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
- Your own notes are in the home timeline whether or not you follow yourself
- Starting without a configuration file says where to create one and what to put
  in it

### Deprecated

- `privatekey` in the configuration. Rename it to `key`

### Removed

- **Breaking:** the `Suspend` action, and `Ctrl-z`, which was bound to it
- **Breaking:** `-t` / `--tick-rate` and `-f` / `--frame-rate`. nostui now draws
  when something changes rather than at a fixed rate
- The row at the top of the screen that counted ticks and frames per second

### Fixed

- Typing a letter bound to an action no longer runs the action while you are
  writing a note. `q` quit nostui, and `n` turned a reply into a new note
- The status bar says a note, reply, reaction or repost was sent only once a
  relay has accepted it, and gives the reason when none did. It used to say so at
  once, whatever happened next
- A note holding nothing but spaces or blank lines is no longer published
- The selection stays on the same note when an older one arrives
- nostui no longer keeps a CPU core busy while it has nothing to do

### Security

- nostui refuses a relay whose certificate was issued through one of the eight
  eMudhra intermediate authorities whose [private keys were compromised][emudhra].
  The v0.1.1 binaries accept one, so whoever holds such a key can pass for any
  relay

[unreleased]: https://github.com/akiomik/nostui/compare/v0.1.1...HEAD
[emudhra]: https://emudhra.we-have-a-problem.com/
[releases]: https://github.com/akiomik/nostui/releases
