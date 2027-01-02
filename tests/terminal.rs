//! The built binary on a real terminal, against a real relay.
//!
//! Everything between `main` and the application's `update` is wiring: the key crossterm
//! decodes, the subscription that carries it, the worker that talks to relays, the frame
//! that reaches the terminal, the terminal that is handed back at the end. A unit test
//! stands on one side of that wiring and cannot see it come loose. So these run nostui on
//! a pseudo-terminal, type at it, and assert on the two things outside it: what the
//! screen shows, and what the relay holds.
//!
//! The relay is `nostr-sdk`'s, on a loopback port of its own per test. Nothing here
//! reaches the network.
//!
//! Every wait is for something to become true, with a deadline that only a failure
//! reaches. Nothing sleeps for a fixed time and then looks, so a slow machine is slow
//! here rather than red. A wait that fails prints the screen and the log.
//!
//! Unix only: the pseudo-terminal, and the signal one of these sends, are.
#![cfg(unix)]

mod support;

use std::net::TcpListener;
use std::num::NonZeroU16;

use nostr_sdk::prelude::*;
use nostui::Result;
use pretty_assertions::assert_eq;

#[cfg(target_os = "linux")]
use support::session_bus::SessionBus;
use support::{Nostui, World};

const CTRL_C: &str = "\x03";
const CTRL_G: &str = "\x07";
const CTRL_P: &str = "\x10";
const CTRL_S: &str = "\x13";
const CTRL_W: &str = "\x17";
const CTRL_Z: &str = "\x1a";
const ESC: &str = "\x1b";

#[tokio::test(flavor = "multi_thread")]
async fn the_home_feed_shows_what_followed_accounts_wrote() -> Result<()> {
    let world = World::new().await?;
    let alice = Keys::generate();
    let stranger = Keys::generate();
    world.follow(&[&alice]).await?;
    world.name(&alice, "alice").await?;
    world
        .note(&alice, "a note from a followed account", 20)
        .await?;
    world.note(&stranger, "a note from a stranger", 10).await?;

    let nostui = Nostui::start(&world.config())?;

    nostui.wait_for("the note under its author's name", |screen| {
        screen.contains("a note from a followed account") && screen.contains("alice")
    });
    // The stranger's note is the newer one, so it would have been drawn above.
    assert!(!nostui.screen().contains("a note from a stranger"));

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_published_while_nostui_runs_appears_without_a_key_being_pressed() -> Result<()> {
    let world = World::new().await?;
    world
        .note(&world.me, "written before the start", 20)
        .await?;
    let nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("written before the start");

    world.new_note(&world.me, "written after the start").await?;

    nostui.wait_for_text("written after the start");

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_composed_note_reaches_the_relay_and_the_screen_says_so() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    // `q` quits and `n` opens the composer outside it; inside it they are letters.
    nostui.draft("n", "quit? no, 日本語")?;
    nostui.press(CTRL_P)?;

    nostui.wait_for_text("[Posted] quit? no, 日本語");
    let notes = world.events_by_me(Kind::TextNote).await?;
    let contents: Vec<&str> = notes.iter().map(|note| note.content.as_str()).collect();
    assert_eq!(contents, ["quit? no, 日本語", "an earlier note"]);

    Ok(())
}

/// A paste is the whole draft in one read. nostui does not ask for bracketed paste, so
/// it arrives as keys, and the one that opens the composer can be among them.
#[tokio::test(flavor = "multi_thread")]
async fn keys_that_arrive_all_at_once_make_the_draft_they_spell() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    nostui.press("nthe quick brown fox jumps over the lazy dog")?;

    nostui.wait_for_text("│the quick brown fox jumps over the lazy dog ");

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_draft_reaches_no_relay_and_is_there_to_go_on_with() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    nostui.draft("n", "never mind")?;
    nostui.press(ESC)?;
    nostui.wait_for("the composer to close", |screen| {
        !screen.contains("never mind")
    });

    // Posted in the end, so the relay is asked after something that came later than the
    // cancelled one would have: both go down one queue.
    nostui.press("n")?;
    nostui.wait_for_text("never mind");
    nostui.press(", this one")?;
    nostui.wait_for_text("never mind, this one");
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[Posted] never mind, this one");
    let notes = world.events_by_me(Kind::TextNote).await?;
    let contents: Vec<&str> = notes.iter().map(|note| note.content.as_str()).collect();
    assert_eq!(contents, ["never mind, this one", "an earlier note"]);

    // And once it is posted, it is not.
    nostui.draft("n", "another")?;
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[Posted] another");

    Ok(())
}

/// `x` is bound to submitting as well, and is a letter here all the same.
#[tokio::test(flavor = "multi_thread")]
async fn the_configured_keys_close_and_submit_a_draft() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config_with_keybindings(
        r#""<Ctrl-g>": "Unselect", "<Ctrl-s>": "SubmitTextNote", "<x>": "SubmitTextNote""#,
    ))?;
    nostui.wait_for_text("an earlier note");

    nostui.draft("n", "six words")?;
    nostui.press(CTRL_G)?;
    nostui.wait_for("the composer to close", |screen| {
        !screen.contains("six words")
    });
    nostui.press("n")?;
    nostui.wait_for_text("six words");
    nostui.press(CTRL_S)?;

    nostui.wait_for_text("[Posted] six words");

    Ok(())
}

/// A held key reaches nostui as this: the same byte, over and over.
///
/// Counted in the log and not on the relay: reactions made within one second are the same
/// event down to its ID, so the relay would show one however many were sent.
#[tokio::test(flavor = "multi_thread")]
async fn holding_a_key_publishes_one_reaction_and_one_repost() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    nostui.select_newest()?;
    nostui.press("fffff")?;
    nostui.wait_for_text("[Reacted]");
    nostui.press("ttttt")?;
    nostui.wait_for_text("[Reposted]");
    nostui.press("ft")?;
    // Everything goes down one queue, so by the time this is posted the rest is there.
    nostui.draft("n", "done")?;
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[Posted] done");

    let log = nostui.log();
    for sent in ["Reaction event: ", "Repost event: "] {
        assert_eq!(log.matches(sent).count(), 1, "{sent:?} in: {log}");
    }

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_a_reaction_and_a_repost_all_name_the_selected_note() -> Result<()> {
    let world = World::new().await?;
    let alice = Keys::generate();
    world.follow(&[&alice]).await?;
    world.note(&alice, "the older note", 30).await?;
    let target = world.note(&alice, "the selected note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for("both notes", |screen| {
        screen.contains("the older note") && screen.contains("the selected note")
    });

    nostui.select_newest()?;
    nostui.press("f")?;
    nostui.wait_for_text("[Reacted]");
    nostui.press("t")?;
    nostui.wait_for_text("[Reposted]");
    nostui.draft("r", "a reply")?;
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[Replied] a reply");

    for kind in [Kind::Reaction, Kind::Repost, Kind::TextNote] {
        let events = world.events_by_me(kind).await?;
        let named: Vec<Vec<EventId>> = events
            .iter()
            .map(|event| event.tags.event_ids().collect())
            .collect();
        assert_eq!(named, [vec![target.id]], "{kind:?}");
    }

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_every_relay_refuses_is_not_called_posted() -> Result<()> {
    let world = World::refusing_notes_by_me().await?;
    let alice = Keys::generate();
    world.follow(&[&alice]).await?;
    world.note(&alice, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    nostui.draft("n", "unwelcome")?;
    nostui.press(CTRL_P)?;

    nostui.wait_for_text("[ERR: Note] draft kept: no relay confirmed the event");

    // The answer can come while a key is held down, and is still there after it.
    nostui.press("ggGjk")?;
    nostui.press("m")?;
    nostui.wait_for("another tab, and the error", |screen| {
        screen.contains("No notes to display") && screen.contains("[ERR: Note]")
    });
    nostui.press(ESC)?;
    nostui.wait_for("the error to go", |screen| !screen.contains("[ERR"));

    Ok(())
}

/// A new account on a relay that has nothing for it: nothing arrives to end a wait.
#[tokio::test(flavor = "multi_thread")]
async fn with_no_notes_at_all_nothing_says_loading_and_the_keys_work() -> Result<()> {
    let world = World::new().await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("[Home] loaded");

    nostui.press("m")?;
    nostui.wait_for_text("[Mention] loaded");

    Ok(())
}

/// Which is not the same as having nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_will_not_send_any_notes_is_an_error() -> Result<()> {
    let world = World::refusing_queries().await?;

    let nostui = Nostui::start(&world.config())?;

    nostui.wait_for_text("[ERR: Home] no relay would send the notes");
    assert!(nostui.screen().contains("blocked"), "{}", nostui.screen());

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_reply_comes_back_as_that_reply_and_can_be_sent_again() -> Result<()> {
    let world = World::refusing_my_first_note().await?;
    let alice = Keys::generate();
    world.follow(&[&alice]).await?;
    let target = world.note(&alice, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    nostui.select_newest()?;
    nostui.draft("r", "a reply")?;
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[ERR: Reply] draft kept: no relay confirmed the event");

    // By the key for a new note, and closed once on the way: neither makes it one.
    for _ in 0..2 {
        nostui.press("n")?;
        nostui.wait_for("the reply in the composer", |screen| {
            screen.contains("Retry reply to") && screen.contains("│a reply ")
        });
        nostui.press(ESC)?;
        nostui.wait_for("the composer to close", |screen| {
            !screen.contains("Retry reply to")
        });
    }
    nostui.press("n")?;
    nostui.wait_for_text("Retry reply to");
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[Replied] a reply");

    let notes = world.events_by_me(Kind::TextNote).await?;
    let sent: Vec<(&str, Vec<EventId>)> = notes
        .iter()
        .map(|note| (note.content.as_str(), note.tags.event_ids().collect()))
        .collect();
    assert_eq!(sent, [("a reply", vec![target.id])]);

    Ok(())
}

/// The relay stores the note after nostui has given up on it, which nobody can see from
/// the error. Takes as long as nostui waits for an answer: ten seconds.
#[tokio::test(flavor = "multi_thread")]
async fn sending_a_failed_note_again_does_not_make_two_of_one_a_relay_took_late() -> Result<()> {
    let me = Keys::generate();
    let (world, gate) = World::holding_notes_by(&me).await?;
    let alice = Keys::generate();
    world.follow(&[&alice]).await?;
    world.note(&alice, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    nostui.draft("n", "only once")?;
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[ERR: Note] draft kept: no relay confirmed the event");
    gate.add_permits(1);

    nostui.press("n")?;
    nostui.wait_for_text("Retry note");
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[Posted] only once");

    assert_eq!(world.events_by_me(Kind::TextNote).await?.len(), 1);

    Ok(())
}

/// One relay of the two answers, and the other says nothing for as long as this runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_slow_to_answer_a_note_holds_up_nothing_else() -> Result<()> {
    let world = World::new().await?;
    let alice = Keys::generate();
    world.follow(&[&alice]).await?;
    world.note(&alice, "an earlier note", 20).await?;
    world.mention(&Keys::generate(), "a mention", 10).await?;
    let (slow, _gate) = World::holding_notes_by(&world.me).await?;
    let mut nostui = Nostui::start(&world.config_with_relay_of(&slow))?;
    nostui.wait_for_text("an earlier note");

    nostui.draft("n", "on its way")?;
    nostui.press(CTRL_P)?;
    nostui.wait_for_text("[Sending] on its way");

    world.new_note(&alice, "written meanwhile").await?;
    nostui.wait_for("a new note before the answer", |screen| {
        screen.contains("written meanwhile") && screen.contains("[Sending] on its way")
    });

    nostui.press("m")?;
    nostui.wait_for_text("a mention");
    // The answer writes over whatever the bar says, so it has not come.
    assert!(!nostui.screen().contains("[Posted]"), "{}", nostui.screen());

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_npub_reads_the_feed_and_publishes_nothing() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let Ok(npub) = world.me.public_key().to_bech32();
    let mut nostui = Nostui::start(&world.config_with_key(&npub))?;
    nostui.wait_for_text("an earlier note");

    nostui.draft("n", "signed by nobody")?;
    nostui.press(CTRL_P)?;

    nostui.wait_for_text("[ERR: Note] read-only mode");
    assert_eq!(world.events_by_me(Kind::TextNote).await?.len(), 1);

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_author_tab_shows_the_author_and_closing_it_returns_home() -> Result<()> {
    let world = World::new().await?;
    let alice = Keys::generate();
    world.follow(&[&alice]).await?;
    world.note(&world.me, "written by me", 30).await?;
    world.note(&alice, "written by alice", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for("both notes", |screen| {
        screen.contains("written by me") && screen.contains("written by alice")
    });

    nostui.select_newest()?;
    nostui.press("i")?;
    nostui.wait_for("a tab holding only her note", |screen| {
        screen.contains("written by alice") && !screen.contains("written by me")
    });

    nostui.press(CTRL_W)?;
    nostui.wait_for("the home tab again", |screen| {
        screen.contains("written by alice") && screen.contains("written by me")
    });

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mention_tab_shows_a_stranger_the_home_feed_does_not() -> Result<()> {
    let world = World::new().await?;
    let stranger = Keys::generate();
    world.note(&world.me, "written by me", 30).await?;
    world
        .mention(&stranger, "a stranger says hello", 20)
        .await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("written by me");
    assert!(!nostui.screen().contains("a stranger says hello"));

    nostui.press("m")?;

    nostui.wait_for("a tab holding only the mention", |screen| {
        screen.contains("a stranger says hello") && !screen.contains("written by me")
    });

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn scrolling_past_the_last_note_loads_older_ones() -> Result<()> {
    let world = World::new().await?;
    // One page is 50, so the first of these is left behind it.
    for age in (1..=51).rev() {
        world
            .note(&world.me, &format!("note {age:02}"), age * 10)
            .await?;
    }
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("note 01");

    // Pressed again until it lands: "the last note" is whichever has arrived so far.
    nostui.press_until("G", "the last note of the first page", |screen| {
        screen.contains("note 50")
    })?;
    assert!(!nostui.screen().contains("note 51"));
    nostui.press("j")?;

    nostui.press_until("G", "the note before the first page", |screen| {
        screen.contains("note 51")
    })?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resized_terminal_is_redrawn_to_its_new_size() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");

    let (rows, cols) = (NonZeroU16::new(12), NonZeroU16::new(50));
    nostui.resize(rows.expect("not zero"), cols.expect("not zero"))?;

    nostui.wait_for("the status bar on the new bottom row", |screen| {
        screen
            .lines()
            .nth(11)
            .is_some_and(|row| row.contains("[Home]"))
            && screen.contains("an earlier note")
    });

    Ok(())
}

/// The keys whose action is gone are pressed before one that publishes, and all three go
/// down one queue: a reaction from `f`, its default now, would be on the relay by then.
#[tokio::test(flavor = "multi_thread")]
async fn a_v0_1_1_configuration_signs_in_and_its_retired_keys_do_nothing() -> Result<()> {
    let world = World::new().await?;
    let target = world.note(&world.me, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.v0_1_1_config())?;
    nostui.wait_for_text("an earlier note");

    nostui.select_newest()?;
    nostui.press("f")?;
    nostui.press(CTRL_Z)?;
    nostui.press("t")?;
    nostui.wait_for_text("[Reposted]");

    let reposts = world.events_by_me(Kind::Repost).await?;
    let reposted: Vec<EventId> = reposts
        .iter()
        .flat_map(|repost| repost.tags.event_ids())
        .collect();
    assert_eq!(reposted, [target.id]);
    assert_eq!(world.events_by_me(Kind::Reaction).await?.len(), 0);

    let log = nostui.log();
    for ignored in ["`privatekey`", "`styles`", "`Suspend`", "`Refresh`"] {
        assert!(
            log.lines()
                .any(|line| line.contains("WARN") && line.contains(ignored)),
            "no warning about {ignored} in: {log}"
        );
    }

    Ok(())
}

/// Somebody who never opens the log has to learn of it from using nostui, so it has to
/// outlast what else the screen has to say: the status bar moves on, and the composer
/// covers half of the timeline.
#[tokio::test(flavor = "multi_thread")]
async fn what_0_3_0_refuses_stays_on_the_screen_while_nostui_is_used() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let says_what_to_change = |screen: &str| {
        [
            "before nostui 0.3.0",
            "rename `privatekey` to `key`",
            "delete from `keybindings.Home`: <Ctrl-z> (Suspend), <f> (Refresh)",
        ]
        .iter()
        .all(|text| screen.contains(text))
    };
    let mut nostui = Nostui::start(&world.v0_1_1_config())?;

    nostui.wait_for("the note, and what to change", |screen| {
        screen.contains("an earlier note") && says_what_to_change(screen)
    });
    nostui.select_newest()?;
    nostui.press("t")?;
    nostui.wait_for("it beside a later message", |screen| {
        screen.contains("[Reposted]") && says_what_to_change(screen)
    });
    nostui.draft("n", "a draft")?;
    nostui.wait_for("it beside the composer", |screen| {
        screen.contains("a draft") && says_what_to_change(screen)
    });

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_configuration_0_3_0_accepts_is_told_nothing() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let nostui = Nostui::start(&world.config())?;

    nostui.wait_for_text("an earlier note");

    assert!(!nostui.screen().contains("0.3.0"), "{}", nostui.screen());

    Ok(())
}

/// Each of these once started nostui with the setting dropped, or as another account.
#[tokio::test(flavor = "multi_thread")]
async fn a_configuration_that_would_be_misread_is_refused_before_the_screen_is_taken() -> Result<()>
{
    let world = World::new().await?;
    let Ok(nsec) = world.me.secret_key().to_bech32();

    for (setting, problem) in [
        (
            r#""key": "KEY", "keybindings": {"Home": {"<z><x>": "Quit"}}"#,
            "`keybindings.Home.<z><x>`",
        ),
        (
            r#""key": "KEY", "keybindings": {"<z>": "Quit"}"#,
            "`keybindings.<z>`",
        ),
        (
            r#""key": "nsec1typo", "privatekey": "KEY""#,
            "`key` is not a valid nsec or npub",
        ),
    ] {
        let mut nostui = Nostui::start(&format!("{{{}}}", setting.replace("KEY", &nsec)))?;

        assert!(!nostui.wait_for_exit()?.success(), "{setting}");
        let screen = nostui.screen();
        assert!(screen.contains(problem), "{setting}\n{screen}");
        assert!(!screen.contains(&nsec), "the key is on the screen");
        assert!(!nostui.holds_the_terminal(), "{setting}");
    }

    Ok(())
}

/// Every way out: the key, the one a raw terminal delivers as a byte, and the signal a
/// terminal never sees.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_exits_cleanly_and_hands_the_terminal_back() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;

    for way_out in ["q", CTRL_C, "SIGINT"] {
        let mut nostui = Nostui::start(&world.config())?;
        nostui.wait_for_text("an earlier note");
        assert!(nostui.holds_the_terminal(), "{way_out:?}");

        if way_out == "SIGINT" {
            nostui.interrupt()?;
        } else {
            nostui.press(way_out)?;
        }

        assert!(nostui.wait_for_exit()?.success(), "{way_out:?}");
        assert!(!nostui.holds_the_terminal(), "{way_out:?}");
    }

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_is_not_there_leaves_nostui_usable() -> Result<()> {
    // Bound and dropped, so nothing is listening on it.
    let vacant = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let world = World::new().await?;
    let Ok(nsec) = world.me.secret_key().to_bech32();
    let config = format!(r#"{{"key": "{nsec}", "relays": ["ws://{vacant}"]}}"#);

    let mut nostui = Nostui::start(&config)?;
    nostui.wait_for_text("No notes to display");
    nostui.wait_for_text("not connected, retrying");
    nostui.draft("n", "still here")?;
    nostui.press(ESC)?;
    // Waited for, or the two would be read as one key: `Esc` is how `Alt` is spelled.
    nostui.wait_for("the composer to close", |screen| {
        !screen.contains("still here")
    });
    nostui.press("q")?;

    assert!(nostui.wait_for_exit()?.success());

    Ok(())
}

/// Takes until nostr-sdk tries the relay again, which is ten seconds.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_relay_is_on_the_screen_until_it_is_back_and_what_was_missed_arrives() -> Result<()>
{
    let world = World::new().await?;
    let me = world.me.clone();
    world.note(&me, "an earlier note", 20).await?;
    let mut nostui = Nostui::start(&world.config())?;
    nostui.wait_for_text("an earlier note");
    nostui.wait_for("nothing to be wrong", |screen| !screen.contains("connect"));

    let port = world.stop().await?;
    nostui.wait_for_text("not connected, retrying");

    // Whatever somebody does meanwhile, it stays.
    nostui.select_newest()?;
    nostui.draft("n", "a draft")?;
    nostui.press(ESC)?;
    nostui.wait_for("the composer to close", |screen| {
        !screen.contains("a draft")
    });
    nostui.press("m")?;
    nostui.wait_for("an empty tab, and why it is empty", |screen| {
        screen.contains("No notes to display") && screen.contains("not connected, retrying")
    });

    let world = World::on_port(port, me).await?;
    world
        .mention(&Keys::generate(), "a mention from meanwhile", 5)
        .await?;
    nostui.wait_for("the mention, and nothing wrong", |screen| {
        screen.contains("a mention from meanwhile") && !screen.contains("connected")
    });

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_one_relay_of_two_is_on_the_screen() -> Result<()> {
    let world = World::new().await?;
    world.note(&world.me, "an earlier note", 20).await?;
    let other = World::new().await?;
    let nostui = Nostui::start(&world.config_with_relay_of(&other))?;
    nostui.wait_for_text("an earlier note");

    other.stop().await?;

    nostui.wait_for_text("1 of 2 relays connected");

    Ok(())
}

/// Starting nostui before the network is up. Takes until nostr-sdk tries the relay again,
/// which is ten seconds.
#[tokio::test(flavor = "multi_thread")]
async fn followed_accounts_appear_once_a_relay_that_was_late_is_there() -> Result<()> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let me = Keys::generate();
    let Ok(nsec) = me.secret_key().to_bech32();
    let nostui = Nostui::start(&format!(
        r#"{{"key": "{nsec}", "relays": ["ws://127.0.0.1:{port}"]}}"#
    ))?;
    nostui.wait_for_text("[ERR: Home] the people you follow are not known yet");

    let world = World::on_port(port, me).await?;
    let alice = Keys::generate();
    world.follow(&[&alice]).await?;
    world
        .note(&alice, "a note from a followed account", 20)
        .await?;

    nostui.wait_for("her note, and the bar not in error", |screen| {
        screen.contains("a note from a followed account") && screen.contains("[Home] loaded")
    });

    Ok(())
}

/// The track can only arrive through a source opened after the first one failed, and
/// nobody presses a key to help it along (#529).
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_track_is_shown_even_if_the_session_bus_was_late() -> Result<()> {
    let world = World::new().await?;
    let mut bus = SessionBus::not_started("late");
    let nostui = Nostui::start_with_env(
        &world.config_with_music_status(),
        &[("DBUS_SESSION_BUS_ADDRESS", &bus.address())],
    )?;
    nostui.wait_for_log("media source failed");

    bus.start()?;
    let player = tokio::spawn(async move { bus.play("Song", "Artist").await });

    nostui.wait_for_text("[Playing] Song - Artist");
    player.abort();

    Ok(())
}
