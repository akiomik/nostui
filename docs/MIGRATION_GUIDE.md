# Migration Guide

What an upgrade needs from you. [CHANGELOG.md](../CHANGELOG.md) has everything else
that changed.

## v0.1.1 → v0.2.0

nostui 0.2.0 reads the configuration of v0.1.1 as it is, apart from what the first
table names. It stays in the same directory.

**Do this before you upgrade**, or nostui does not start:

| If you | Do this |
| --- | --- |
| pass `--tick-rate`, `-t`, `--frame-rate` or `-f` | [Drop the option](#removed---tick-rate-and---frame-rate) |
| bound a sequence of keys, such as `<z><x>` | [Bind a single key](#changed-keybindings-that-cannot-work-are-refused) |
| have a configuration file that nostui cannot read, for example because of its permissions | [Make it readable, or remove it](#changed-which-configuration-files-are-read) |
| run a released binary on arm64 or i686 Linux with a glibc older than 2.35 | [Build from source](#changed-release-binaries-and-building-from-source) |
| build from source with a Rust older than 1.88 | [Update Rust](#changed-release-binaries-and-building-from-source) |

**Something you do may work differently:**

| If you | Read |
| --- | --- |
| submit or close a note with a key that types a character, such as `<x>` | [Bind a key that types nothing](#changed-a-key-that-types-a-character-does-not-submit-a-note) |
| quit with `Ctrl-c` or `Ctrl-d` while writing a note | [Press `Esc` first](#changed-ctrl-c-and-ctrl-d-do-not-quit-while-you-are-writing-a-note) |
| suspend nostui with `Ctrl-z` | [Quit instead](#removed-suspend) |
| have a `config.yml`, or a blank `NOSTUI_CONFIG` or `NOSTUI_DATA` | [Which files are read](#changed-which-configuration-files-are-read) |
| parse the output of `--version` | [The commit is gone](#changed---version-no-longer-includes-the-commit) |
| use the crate as a library | [It is not supported](#the-crate-as-a-library) |

**Do this before 0.3.0**, which does not start otherwise. Until then nostui works, and
lists what to change above the status bar:

| If your configuration has | Do this |
| --- | --- |
| `privatekey` | [Rename it to `key`](#deprecated-privatekey) |
| a key bound to `Suspend`, as the configuration v0.1.1 ships does for `<Ctrl-z>`, or to `Tick`, `Render`, `Resume`, `Refresh` or `Help` | [Remove the binding](#removed-suspend) |

### Breaking changes

#### Removed: `--tick-rate` and `--frame-rate`

**What changed:**
- `-t` / `--tick-rate` and `-f` / `--frame-rate` are gone, and nostui stops with `error: unexpected argument` when it is given one
- nostui draws when something changes, rather than at a fixed rate, so there is nothing left for them to set. The row at the top of the screen that counted ticks and frames is gone too

**What to do:**

Drop the option wherever nostui is launched: a shell alias, a `.desktop` entry, a systemd unit or a wrapper script.

```diff
- nostui --tick-rate 16 --frame-rate 30
+ nostui
```

---

#### Changed: Keybindings that cannot work are refused

**What changed:**
- A binding to a sequence of keys, such as `<z><x>`, stops nostui from starting. In v0.1.1 a sequence worked only when every key arrived within one tick, and there is no tick any more
- The error for this, and for an unknown screen, action or key, names the binding and the file

**What to do:**

Bind a single key instead:

```diff
{
  "keybindings": {
    "Home": {
-     "<z><x>": "Quit"
+     "<z>": "Quit"
    }
  }
}
```

---

#### Changed: Release binaries and building from source

**What changed:**
- The Linux binaries are now built on Ubuntu 22.04. The arm64 and i686 ones may need up to glibc 2.35, where those of v0.1.1 needed 2.18. The x86_64 one needs at most 2.35, where that of v0.1.1 needed 2.39
- The `.sha256` file for Windows now holds the hash and the file name, like those for the other platforms, rather than the hash alone
- Building from source needs Rust 1.88, where v0.1.1 needed 1.85

**What to do:**

On an arm64 or i686 Linux with an older glibc, build nostui from source.

---

#### Changed: A key that types a character does not submit a note

**What changed:**
- `SubmitTextNote` and `Unselect` still work in the note input on the keys you bound them to, except for a key that types a character, such as `<x>` or `<space>`. That key types its character. In v0.1.1 it submitted or closed the note, even in the middle of a word
- `Ctrl-p` always submits and `Esc` always closes, whatever they are bound to

**What to do:**

Use `Ctrl-p`, or bind a key that types nothing:

```diff
{
  "keybindings": {
    "Home": {
-     "<x>": "SubmitTextNote"
+     "<Ctrl-s>": "SubmitTextNote"
    }
  }
}
```

---

#### Changed: `Ctrl-c` and `Ctrl-d` do not quit while you are writing a note

**What changed:**
- While the note input is open, both keys go to the text. In v0.1.1 they quit nostui, as did `q`, and the note was lost

**What to do:**

Press `Esc` to close the input first, then quit.

---

#### Removed: Suspend

**What changed:**
- The `Suspend` action is gone, and with it `Ctrl-z`, which was bound to it
- A configuration that still binds a key to `Suspend` is read as before. The key does nothing, and nostui names the binding above the status bar until you remove it
- `Tick`, `Render`, `Resume`, `Refresh` and `Help` were accepted as action names too, and are treated in the same way
- From 0.3.0, nostui will refuse to start with any of these names, as it does with any other unknown action

**What to do:**

Quit with `q` and start nostui again when you need it, or keep it in another window of your terminal.

Remove any bindings to these names before 0.3.0:

```diff
{
  "keybindings": {
    "Home": {
      "<q>": "Quit",
-     "<Ctrl-z>": "Suspend",
      "<n>": "NewTextNote"
    }
  }
}
```

---

#### Changed: Which configuration files are read

**What changed:**
- `config.yml` is read. Where `config.yaml` exists too, it overrides `config.yml`
- A configuration file that exists and cannot be read, for example because of its permissions, stops nostui from starting, even beside one that can. It used to be skipped
- `NOSTUI_CONFIG` and `NOSTUI_DATA` are treated as unset when they are blank. A blank one used to mean the working directory

**What to do:**

1. Make a file that cannot be read readable, or remove it
2. Check that a `config.yml` left in the configuration directory is one you want. `nostui --version` prints where that is
3. If you relied on a blank variable, set it to `.` instead

---

#### Changed: `--version` no longer includes the commit

**What changed:**
- The first line is now the package version alone, such as `nostui v0.2.0`. v0.1.1 printed `nostui v0.1.1-v0.1.1-0-g55d6aac`

**What to do:**

Nothing, unless a script of yours parses that line.

### Removed without effect

#### Removed: `styles`

`styles` is ignored, whatever it holds, and a warning says so in the log, which is `nostui.log` in the data directory that `nostui --version` prints. No version of nostui has drawn anything with it. From 0.3.0 the warning goes away too, and `styles` is treated like any other name nostui does not know.

There is nothing you need to do. Remove `styles` from your configuration file to stop the warning.

### Deprecated

#### Deprecated: `privatekey`

**What changed:**
- `key` replaces `privatekey`. It also takes an `npub...` public key, with which nostui is read-only
- `privatekey` keeps working throughout 0.2.x, with a notice above the status bar, and **will be removed in 0.3.0**
- When both are set, only `key` is used. A `key` that does not parse is an error, and does not fall back to `privatekey`

**What to do:**

Rename `privatekey` to `key` before 0.3.0:

```diff
{
- "privatekey": "nsec1...",
+ "key": "nsec1...",
  "relays": ["wss://nos.lol"]
}
```

### The crate as a library

Most of the public items of v0.1.1 are gone or have moved. Using the crate as a library is not supported, and its Rust API can change in any release, so there are no steps for it here.
