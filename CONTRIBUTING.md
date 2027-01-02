# Contributing

Issues and pull requests are welcome.

Where code goes is written down already: [docs/architecture.md](docs/architecture.md)
has the layers, the direction dependencies may point, and the contracts that
connect them.

What follows is the rest: the conventions that hold by agreement rather than by
a check, and the checks `just fmt`, `just lint` and `just test` leave out.

## Language

Everything published is written in English — code, comments, documentation,
commit messages, and the titles and bodies of pull requests and issues. Where
something will be read decides it, not what kind of thing it is.

That is about prose somebody wrote to be read. Text that a test or a benchmark
operates on is data: `wrap_text`'s CJK literals are the double-width columns its
tests and its bench are about, and replacing them with ASCII would leave the
tests green and the benchmark measuring something else.

## Commit messages and pull request titles

[Conventional Commits][cc]: `type: summary`, with `feat`, `fix`, `docs`,
`refactor`, `perf`, `test`, `build`, `ci`, `chore` and `revert` as the types, an
optional scope, and `!` before the `:` for a breaking change.

The summary states what the change claims, not which file it touched:

```
fix: an empty composer published an empty note
test: "every profile" needs more than one profile
docs: a stopped media source is restarted by the next message, not never
```

Pull request titles take the same shape. Nothing verifies any of this.

## The changelog

`CHANGELOG.md` follows [Keep a Changelog][kac]. Write the entry by hand, under
`## [Unreleased]`, in the same pull request as the change.

An entry goes in when the change reaches someone who runs nostui: what it shows
or does, its configuration, keys and command line, the released binaries, or the
Rust version needed to build it. Refactoring, tests, CI and documentation do not
get one, and neither does a dependency update, unless it changed what nostui
does. A defect that no release carried needs none either, so read the section
before adding to it: a change to something still unreleased edits the entry that
is there.

Say what changed for that person, as a commit summary would: the claim, not the
file. Open the entry with `**Breaking:**` when an upgrade can need something from
them, and put what to do in [docs/MIGRATION_GUIDE.md](docs/MIGRATION_GUIDE.md)
rather than here. When something is deprecated, the entry names the release that
removes it.

The pull request that bumps the version renames `## [Unreleased]` to
`## [X.Y.Z] - YYYY-MM-DD` and opens an empty one above it. At the bottom it adds
`[X.Y.Z]`, pointing at `releases/tag/vX.Y.Z`, and repoints `[unreleased]` at
`compare/vX.Y.Z...HEAD`.

The section becomes the text of the GitHub release page, and a tag whose version has
none is not released. `scripts/release-notes.sh X.Y.Z vX.Y.Z` prints that text, and
so does the summary of the `CD` run of every pull request.

## Tests

Tests live in a `mod tests` at the end of the file they exercise, the one
doctest aside. `tests/` holds the integration tests: the ones that stand the
crate up and drive it from outside, rather than exercising the item they sit
next to. A test you could write either way goes beside the code it is about.

### A name says what is asserted

The name states the claim rather than the function under test —
`new_holds_no_profiles`, not `new` — and carries no `test_` prefix, since
`#[test]` already says that
([#541](https://github.com/akiomik/nostui/issues/541),
[#547](https://github.com/akiomik/nostui/pull/547)). Where the subject is a free
function the prefix was load-bearing as well: `mod tests` pulls the outer module
in with `use super::*`, so a test named `shorten_npub` shadows the function it
means to call.

A name that quantifies has to earn it. `every`, `only`, `in order` and `never`
each need enough cases in the body that a wrong implementation fails.

### A test nobody watched fail is not a test

The defect this repository keeps producing is not a wrong assertion but an inert
one — a test that passes whether or not the change under it is present. Break
the implementation, run `cargo test <filter>`, watch the failure, then put it
back. Reasoning that an assertion must be load-bearing has been wrong often
enough that review does not accept it.

Undo the mutation by editing it back out. `git checkout -- <file>` takes the
uncommitted work with it.

### Assertions

- Assert the whole value rather than a field at a time. A field-at-a-time test
  only fails on the fields it happened to name.
- Prefer the form that prints the value on failure: `assert_eq!(maybe, None)`
  over `assert!(maybe.is_none())`. Use plain `assert!` for a genuine `bool`.
- Do not test what a `derive` provides.
- Return `Result` and use `?` rather than calling `unwrap`. This one is checked:
  `Cargo.toml` warns on `unwrap_used` and `just lint` denies warnings. Where `?`
  cannot reach, put `#[allow(clippy::unwrap_used)]` on the item that needs it
  rather than on the module, which would cover every test added later too.

### What only the running binary can show

`tests/terminal.rs` runs nostui on a pseudo-terminal against a local relay, and
asserts on the screen it draws and the events the relay ends up holding. That is
where a key, a subscription, a relay round trip or the terminal being handed back
is tested, because a unit test passes with any of those disconnected. A change to
one of them, or a new action somebody can take, comes with a case there.

`tests/support` has the two halves, `Nostui` and `World`. Wait for what should
become true rather than for a length of time, and type as somebody would: wait for
the composer to be on the screen before typing into it. It runs on Unix, so on
Windows `just test` leaves it out.

### Where the redraw directive is observable

Whether a `Command` was built `without_redraw` can only be read through
`tears::testing::TestStore::redraw_requested`, so those tests live in
`src/runtime.rs` even when the decision they pin is made in `application::state`.
Three things about the store decide whether such a test works:

- `new` asserts that no Tokio runtime is entered, so the test is a plain
  `#[test]`; `#[tokio::test]` panics.
- Read the flag immediately after the `send` under test. It holds one command's
  directive, so anything else dispatched is what you read instead.
- End with `finish()`. Skipping it does not skip the check it makes: the same
  one runs at drop, and fails there rather than at the assertion.

## Before you push

[just](https://github.com/casey/just) runs most of what CI runs:

```console
$ just fmt
$ just lint
$ just test
```

`just fmt` rewrites rather than reports, so commit what it changed: CI runs
`cargo fmt --all --check`, where a reformat left uncommitted fails. `just lint`
needs [typos](https://github.com/crate-ci/typos) on PATH. Both CI jobs that run
tests set `TZ=Asia/Tokyo` and the justfile does not, so an assertion that reads
local time can pass here and fail there. CI also runs Clippy on macOS and Windows,
in the jobs that test there: `just lint` sees only the code your platform compiles.

Two CI jobs are outside all three. `Docs` builds the documentation with warnings
denied, which `just doc` alone does not:

```console
$ RUSTDOCFLAGS='-D warnings' just doc
```

`Code Coverage` is the other, and it is not a required check. When Codecov goes
red, read the uncovered lines rather than the percentage — `just test-cov` gives
the summary, and the lines take a flag it does not pass:

```console
$ cargo llvm-cov --all-features --workspace --show-missing-lines
```

Both need [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov), which CI
installs for itself and a checkout does not have.

Testable logic left uncovered is worth covering, and the entry-point glue that
takes the terminal over or connects to relays is covered by running it, in
`tests/terminal.rs`. What is left after both is better red than bought back with
a contrivance. Say in the pull request which of the two it was.

[cc]: https://www.conventionalcommits.org/en/v1.0.0/
[kac]: https://keepachangelog.com/en/1.1.0/
