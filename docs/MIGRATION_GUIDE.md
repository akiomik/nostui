# Migration Guide

This document describes breaking changes and how to migrate your configuration.

## v0.1.1 → v0.2.0

### Breaking Changes

#### Removed: Suspend functionality

**What changed:**
- The `Suspend` key action has been removed from keybindings
- `SystemMsg::Suspend` has been removed from the message system
- `Ctrl-z` keybinding support has been removed from the default configuration
- A configuration that still binds a key to `Suspend`, as the one v0.1.1 ships does for `<Ctrl-z>`, is read as before. The key does nothing, and a warning in the log names the binding
- `Tick`, `Render`, `Resume`, `Refresh` and `Help` were accepted as action names too, and are treated in the same way
- From 0.3.0, nostui will refuse to start with any of these names, as it does with any other unknown action

**Migration steps:**

1. **Remove the keybinding from your config file**

   Do this before 0.3.0. It also stops the warning. Remove any mappings to `Suspend` or to the other names above:

   ```diff
   {
     "keybindings": {
       "Home": {
         "<q>": "Quit",
   -     "<Ctrl-z>": "Suspend",
         "<n>": "NewTextNote",
         ...
       }
     }
   }
   ```

2. **Use terminal emulator's suspend feature instead**

   Until proper suspend support is implemented in the Tears framework, you can use your terminal emulator's built-in suspend functionality if available. Note that this may cause terminal display corruption and require manual terminal reset (`reset` command) after resuming.

**Workaround:**

If you need to temporarily background the application:
- Use `q` or `Ctrl-c` to quit cleanly
- Restart the application when needed

---

#### Changed: Keybindings that cannot work are refused

**What changed:**
- A binding to a sequence of keys, such as `<z><x>`, stops nostui from starting. In v0.1.1 a sequence worked only when every key arrived within one tick, and there is no tick any more
- The error for this, and for an unknown screen, action or key, names the binding and the file

**Migration steps:**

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

#### Removed: `styles`

**What changed:**
- `styles` is ignored, whatever it holds, and a warning in the log says so. No version of nostui has drawn anything with it
- From 0.3.0 the warning goes away too, and `styles` is treated like any other name nostui does not know

**Migration steps:**

None needed. Remove `styles` from your config file to stop the warning.

---

#### Changed: Which configuration files are read

**What changed:**
- `config.yml` is read. Where `config.yaml` exists too, it overrides `config.yml`
- A configuration file that exists and cannot be read, for example because of its permissions, stops nostui from starting, even beside one that can. It used to be skipped
- `NOSTUI_CONFIG` and `NOSTUI_DATA` are treated as unset when they are blank. A blank one used to mean the working directory

**Migration steps:**

1. Check that a `config.yml` left in the configuration directory is one you want. `nostui --version` prints where that is
2. If you relied on a blank variable, set it to `.` instead

---

#### Removed: FPS counter

**What changed:**
- The row that displayed "X.XX ticks per sec (app) X.XX frames per sec (render)" at the top of the screen is gone, and the line it occupied belongs to the timeline
- `model::fps` and `presentation::widgets::fps` have been removed, along with `AppState::fps` and `AppState::record_tick`
- With them go the application tick they measured: `SystemMsg::Tick`, the `Timer` subscription, `InitFlags::tick_timer`, and `--tick-rate` (see *Removed: `--tick-rate` command line option* below)
- `infrastructure::cli::Cli` loses its `tick_rate` field and now has none
- `SystemMsg` gains `TerminalEventIgnored` in the same change. A terminal event nostui does not act on used to be reported as a tick; it now has its own variant, which is handled by doing nothing

**Reason:**
The counter was a debugging aid and a study of what the framework offers; it never drove a decision a user makes. What it did do was keep the process awake.

Tears 0.11 parks the render loop when an update pass leaves it with nothing to do, and a tick is something to do: the timer fires, a pass runs, the counter is bumped. So an idle nostui woke up 16 times a second forever in order to refresh a number nobody was reading. Removing the counter removes its tick, which is the only periodic wakeup nostui had — everything else it listens to is event-driven.

The render half of this was already addressed: nostui stopped redrawing for ticks that changed no displayed value. That took idle renders from 16 a second to one. This takes them, and the passes, to none.

**Impact:**

1. **As a user**: the counter is gone from the screen, and an idle nostui now genuinely idles. If you were watching it to see whether the application was keeping up, there is no replacement; the logs are the remaining diagnostic.

   **If you use `nip-38`** and the source of "now playing" cannot be started or reports that it has ended, nostui starts it again by itself, waiting longer each time. After five retries without success, about half a minute, it says so in the status bar and stops trying. Restart nostui to try again.

2. **In custom code**: remove references to `state.fps`. There is no equivalent to read.

3. **Using `Cli`**: `cli.tick_rate` no longer exists, and neither does a `Cli { tick_rate }` literal. The struct is now empty.

4. **Matching on `SystemMsg`**: an exhaustive `match` needs an arm for `TerminalEventIgnored` as well as the removal of the `Tick` one, or it stops compiling. There is nothing to do in it.

5. **Constructing `InitFlags`**: drop the `tick_timer` field. A struct literal that still sets it no longer compiles.

   ```diff
   let init_flags = InitFlags {
       pubkey,
       keys,
       config,
       nostr_client: client,
   -   tick_timer: tick_timer_from_rate(args.tick_rate)?,
   };
   ```

---

#### Removed: `--frame-rate` command line option

**What changed:**
- The `-f` / `--frame-rate` option has been removed. Passing it now fails argument parsing with `error: unexpected argument '-f' found`
- There is no replacement option

**Reason:**
The Tears framework removed its frame rate in 0.11.0. Render cadence is now bounded by the update pass: the loop renders when a pass leaves the view dirty and parks when it has no work, so there is no period left to configure. Keeping the option would mean accepting a value and ignoring it.

**Migration steps:**

Drop the option wherever nostui is launched — a shell alias, a `.desktop` entry, a systemd unit, or a wrapper script:

```diff
- nostui --frame-rate 30
+ nostui
```

`--tick-rate` went the same way; see the next entry.

**Note:**
There is no direct replacement, and no remaining option that behaves like the old throttle — nostui takes no options at all now beyond `--help` and `--version`.

Nothing is needed in the idle direction: with the FPS counter and its tick gone, an idle nostui neither renders nor runs an update pass. What has no ceiling any more is relay traffic. Redraws follow inbound events instead of being clamped to 16 fps, so a busy home feed can redraw more often than it used to.

---

#### Removed: `--tick-rate` command line option

**What changed:**
- The `-t` / `--tick-rate` option has been removed. Passing it now fails argument parsing with `error: unexpected argument '-t' found`
- There is no replacement option

**Reason:**
It configured the interval of the application tick, and the tick existed only to feed the FPS counter (see above). With nothing left to drive, an option that accepted a value and changed nothing would be worse than none — the same reasoning that removed `--frame-rate`.

**Migration steps:**

Drop the option wherever nostui is launched — a shell alias, a `.desktop` entry, a systemd unit, or a wrapper script:

```diff
- nostui --tick-rate 16
+ nostui
```

**Note:**
Nothing about nostui's responsiveness depended on this value. Input, relay events, and media events were never delivered on the tick; they have always arrived on their own subscriptions.

---

#### Changed: `Ctrl-c` and `Ctrl-d` do not quit while you are writing a note

**What changed:**
- While the note input is open, both keys go to the text. In v0.1.1 they quit nostui, as did `q`, and the note was lost

**Migration steps:**

Press `Esc` to close the input first, then quit.

---

#### Changed: A key that types a character does not submit a note

**What changed:**
- `SubmitTextNote` and `Unselect` still work in the note input on the keys you bound them to, except for a key that types a character, such as `<x>` or `<space>`. That key types its character. In v0.1.1 it submitted or closed the note, even in the middle of a word
- `Ctrl-p` always submits and `Esc` always closes, whatever they are bound to

**Migration steps:**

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

#### Changed: `--version` no longer includes the commit

**What changed:**
- The first line is now the package version alone, such as `nostui v0.2.0`. v0.1.1 printed `nostui v0.1.1-v0.1.1-0-g55d6aac`

**Migration steps:**

Nothing, unless a script of yours parses that line.

---

#### Changed: Release binaries and building from source

**What changed:**
- The Linux binaries are now built on Ubuntu 22.04. The arm64 and i686 ones may need up to glibc 2.35, where those of v0.1.1 needed 2.18. The x86_64 one needs at most 2.35, where that of v0.1.1 needed 2.39
- The `.sha256` file for Windows now holds the hash and the file name, like those for the other platforms, rather than the hash alone
- Building from source needs a newer Rust: dependencies in `Cargo.lock` declare up to 1.88, where those of v0.1.1 declared up to 1.85

**Migration steps:**

On an arm64 or i686 Linux with an older glibc, build nostui from source.

### Deprecations

#### Deprecated: `privatekey` config field

**What changed:**
- The `privatekey` config field has been replaced by `key`
- `key` also enables readonly mode by accepting an `npub...` public key, which `privatekey` does not support
- `privatekey` is deprecated. It keeps working throughout 0.2.x, with a warning in the log, and **will be removed in 0.3.0**
- When both are set, only `key` is used. A `key` that does not parse is an error, and does not fall back to `privatekey`

**Migration steps:**

Rename `privatekey` to `key` in your config file before 0.3.0:

```diff
{
- "privatekey": "nsec1...",
+ "key": "nsec1...",
  "relays": ["wss://nos.lol"]
}
```
