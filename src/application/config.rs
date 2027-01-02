pub mod keybindings;
pub mod styles;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use config::{builder::DefaultState, ConfigBuilder, ConfigError, Source, Value};
use nostr_sdk::prelude::{Keys, PublicKey};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;

use crate::utils;

const CONFIG: &str = include_str!("../../.config/config.json5");

/// Every name read, and in this order: they are layered, so a later one overrides an
/// earlier one. `config.yml` comes before `config.yaml` because nostui reads it only
/// since 0.2.0, and a stale one must not override the file that was already in use.
const CONFIG_FILES: [(&str, config::FileFormat); 6] = [
    ("config.json5", config::FileFormat::Json5),
    ("config.json", config::FileFormat::Json),
    ("config.yml", config::FileFormat::Yaml),
    ("config.yaml", config::FileFormat::Yaml),
    ("config.toml", config::FileFormat::Toml),
    ("config.ini", config::FileFormat::Ini),
];

/// The file the no-configuration error tells a reader to write, and what to put in it.
const EXAMPLE_FILE: &str = "config.json";
const EXAMPLE_SNIPPET: &str = r#"{"key": "nsec1..."}"#;

#[derive(Clone, Debug, Deserialize, Default)]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(deny_unknown_fields))]
pub struct Nip38Config {
    #[serde(default)]
    #[cfg_attr(
        test,
        schemars(description = "Whether to broadcast what you are playing.")
    )]
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Config {
    /// Read separately, by `keybindings::UserKeyBindings`: its errors name the binding
    /// and the file, and what it ignores has to reach the log.
    #[serde(skip)]
    pub keybindings: keybindings::KeyBindings,
    /// What to change in the configuration before 0.3.0, which does not start with it as
    /// it is. Shown for as long as nostui runs: a warning in the log reaches nobody who
    /// does not look for one. What 0.3.0 only ignores does not belong here.
    #[serde(skip)]
    pub before_0_3_0: Vec<String>,
    #[serde(default)]
    #[cfg_attr(
        test,
        schemars(description = "Relays to connect to. Without any, nostui uses its own list.")
    )]
    pub relays: Vec<String>,
    #[serde(default, rename = "nip-38")]
    #[cfg_attr(
        test,
        schemars(
            description = "Broadcasts what you are playing as a NIP-38 status, which anyone can read."
        )
    )]
    pub nip38: Nip38Config,
}

/// Who nostui runs as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Identity {
    ReadOnly(PublicKey),
    Signer(Keys),
}

/// The two names a key may be configured under.
#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
struct Credentials {
    #[serde(default)]
    #[cfg_attr(
        test,
        schemars(
            with = "String",
            description = "Your nsec, or an npub to start read-only."
        )
    )]
    key: SecretString,
    /// Deprecated: accepted throughout 0.2.x so that a v0.1.1 configuration starts, and
    /// to be removed in 0.3.0.
    #[serde(default)]
    #[cfg_attr(
        test,
        schemars(
            with = "String",
            description = "Deprecated: rename it to `key`. It will be removed in 0.3.0.",
            extend(
                "deprecated" = true,
                "deprecationMessage" = "Rename it to `key`. It will be removed in 0.3.0."
            )
        )
    )]
    privatekey: SecretString,
}

impl Credentials {
    /// `key` when it is set, whatever it holds. Falling back to `privatekey` when `key`
    /// does not parse would sign in as another account over a typo.
    ///
    /// The errors leave out both the value and what the parser said about it, since
    /// either could put part of a secret key on the terminal.
    fn identity(&self) -> Result<Identity, ConfigError> {
        let key = self.key.expose_secret();
        if key.starts_with("npub") {
            return PublicKey::parse(key)
                .map(Identity::ReadOnly)
                .map_err(|_| ConfigError::Message("`key` is not a valid npub".to_owned()));
        }
        if !key.is_empty() {
            return Keys::parse(key)
                .map(Identity::Signer)
                .map_err(|_| ConfigError::Message("`key` is not a valid nsec or npub".to_owned()));
        }

        let privatekey = self.privatekey.expose_secret();
        if !privatekey.is_empty() {
            return Keys::parse(privatekey)
                .map(Identity::Signer)
                .map_err(|_| ConfigError::Message("`privatekey` is not a valid nsec".to_owned()));
        }

        Err(ConfigError::Message(
            "`key` is not set. It takes your nsec, or an npub to start read-only".to_owned(),
        ))
    }

    /// What keeps these from working in 0.3.0. A `privatekey` beside a `key` does not.
    fn change(&self) -> Option<String> {
        (self.key.expose_secret().is_empty() && !self.privatekey.expose_secret().is_empty())
            .then(|| "rename `privatekey` to `key`".to_owned())
    }

    fn warning(&self) -> Option<String> {
        if self.privatekey.expose_secret().is_empty() {
            None
        } else if self.key.expose_secret().is_empty() {
            Some(
                "`privatekey` is deprecated and will be removed in 0.3.0: \
                 rename it to `key`"
                    .to_owned(),
            )
        } else {
            Some(
                "`privatekey` is ignored because `key` is set. It is deprecated and will \
                 be removed in 0.3.0: delete it"
                    .to_owned(),
            )
        }
    }
}

/// What a directory of configuration files amounts to.
#[derive(Debug)]
struct Loaded {
    config: Config,
    identity: Identity,
    /// What was accepted and has no effect, or will stop being accepted.
    warnings: Vec<String>,
}

/// Where a value was written, as the end of a sentence about it.
fn written_in(value: &Value) -> String {
    value
        .origin()
        .map(|file| format!(" in {file}"))
        .unwrap_or_default()
}

/// What to add to an error about the key: the files it was looked for in.
///
/// INI takes a line of JSON for a setting with an odd name, so the object that the
/// no-configuration error shows can be in such a file without a word about it
/// ([#578](https://github.com/akiomik/nostui/issues/578)).
fn read_from(files: &[PathBuf]) -> String {
    let mut lines = String::new();
    for file in files {
        lines.push_str(&format!("\nRead from {}", file.display()));
        let is_ini = file.extension().is_some_and(|extension| extension == "ini");
        if is_ini && fs::read_to_string(file).is_ok_and(|text| text.trim_start().starts_with('{')) {
            lines.push_str(&format!(
                ", which holds JSON. Rename it to {EXAMPLE_FILE}: in this one, write `key = nsec1...`"
            ));
        }
    }

    lines
}

/// The configuration files in `config_dir`, or what to tell someone who has none.
///
/// Each one is read rather than asked about. `Path::exists` answers `false` for a file it
/// may not look at, and a source that is not `required` drops one that cannot be opened,
/// so either way a file its owner can see was passed over in silence
/// ([#584](https://github.com/akiomik/nostui/issues/584)). Only "not found" means absent
/// here; whatever else the system answers is repeated, with no guess at whose fault it is.
fn find_files(
    config_dir: &Path,
) -> Result<(ConfigBuilder<DefaultState>, Vec<PathBuf>), ConfigError> {
    let mut builder = config::Config::builder();
    let mut found = Vec::new();
    let mut unreadable = Vec::new();

    for (file, format) in &CONFIG_FILES {
        let path = config_dir.join(file);

        match fs::read(&path) {
            Ok(_) => {
                found.push(path.clone());
                builder =
                    builder.add_source(config::File::from(path).format(*format).required(false));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => unreadable.push(format!("{file} ({e})")),
        }
    }

    if !found.is_empty() && unreadable.is_empty() {
        return Ok((builder, found));
    }

    // One binding for both, so stderr and the log cannot come to call the same failure
    // different things — matching a pasted terminal against a pasted log is the whole use
    // of having it in both.
    let problem = if unreadable.is_empty() {
        format!("No configuration file found in {}", config_dir.display())
    } else {
        format!(
            "Unable to read {} in {}",
            unreadable.join(", "),
            config_dir.display()
        )
    };
    let advice = if !found.is_empty() {
        "nostui combines every configuration file in that directory, so it does not start \
         without one of them. Make it readable, or remove it."
            .to_owned()
    } else {
        format!(
            "Write {EXAMPLE_FILE} in that directory — create it first if it is not \
             there:\n\
             \x20   {EXAMPLE_SNIPPET}\n\
             An npub instead of an nsec starts nostui read-only."
        )
    };

    // The first line only. A `tracing` event is prefixed with its level and location once
    // however many lines it spans, so a `grep` for ERROR would take that line and leave
    // the instructions behind it — and they are for the person at the terminal, who has
    // them there.
    log::error!("{problem}");
    Err(ConfigError::Message(format!("{problem}\n{advice}")))
}

impl Config {
    /// The configuration in the directory this process uses, and who it signs in as.
    pub fn new() -> Result<(Self, Identity), ConfigError> {
        let loaded = Self::load(&utils::get_config_dir())?;
        for warning in &loaded.warnings {
            log::warn!("{warning}");
        }

        Ok((loaded.config, loaded.identity))
    }

    fn load(config_dir: &Path) -> Result<Loaded, ConfigError> {
        let (builder, files) = find_files(config_dir)?;
        let (mut config, credentials, user, mut warnings) = Self::read(&builder.build()?)?;
        let (defaults, _, default_keybindings, _) = Self::read(
            &config::Config::builder()
                .add_source(config::File::from_str(CONFIG, config::FileFormat::Json5))
                .build()?,
        )?;

        config.before_0_3_0 = credentials
            .change()
            .into_iter()
            .chain(user.change())
            .collect();
        config.keybindings = user.over(default_keybindings);
        if config.relays.is_empty() {
            config.relays = defaults.relays;
        }
        warnings.extend(credentials.warning());

        Ok(Loaded {
            config,
            identity: credentials
                .identity()
                .map_err(|e| ConfigError::Message(format!("{e}{}", read_from(&files))))?,
            warnings,
        })
    }

    /// The parts of one configuration, before the defaults are merged in.
    fn read(
        source: &config::Config,
    ) -> Result<(Self, Credentials, keybindings::UserKeyBindings, Vec<String>), ConfigError> {
        // Taken out as a `Value`, which deserializing would strip of the file it is from.
        let mut values = source.collect()?;
        let mut warnings = Vec::new();

        let keybindings = match values.remove("keybindings") {
            Some(value) => keybindings::UserKeyBindings::read(value, &mut warnings)?,
            None => keybindings::UserKeyBindings::default(),
        };
        // v0.1.1 accepted `styles` and drew nothing with it. This warning is to be
        // removed in 0.3.0, which leaves the name ignored like any other unknown one.
        if values.contains_key("styles") {
            warnings.push("`styles` has no effect and is ignored. Delete it: nostui stops mentioning it in 0.3.0".to_owned());
        }

        Ok((
            source.clone().try_deserialize()?,
            source.clone().try_deserialize()?,
            keybindings,
            warnings,
        ))
    }
}

#[cfg(test)]
mod schema;

#[cfg(test)]
mod tests {
    use std::env;
    use std::path::PathBuf;
    use std::process;

    use color_eyre::eyre::{self, eyre};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use nostr_sdk::prelude::ToBech32;
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    use super::keybindings::Action;
    use super::*;

    /// A configuration directory of one case's own, gone when the case is over.
    struct ConfigDir(PathBuf);

    impl ConfigDir {
        fn new(case: &str) -> io::Result<Self> {
            let dir = env::temp_dir().join(format!("nostui-config-{}-{case}", process::id()));
            fs::create_dir_all(&dir)?;

            Ok(Self(dir))
        }

        fn with(self, file: &str, text: &str) -> io::Result<Self> {
            fs::write(self.0.join(file), text)?;

            Ok(self)
        }

        fn load(&self) -> Result<Loaded, ConfigError> {
            Config::load(&self.0)
        }

        fn error(&self) -> eyre::Result<String> {
            match self.load() {
                Ok(loaded) => Err(eyre!("expected an error, got: {loaded:?}")),
                Err(e) => Ok(e.to_string()),
            }
        }
    }

    impl Drop for ConfigDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn nsec(keys: &Keys) -> eyre::Result<String> {
        Ok(keys.secret_key().to_bech32()?)
    }

    fn press(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty())
    }

    /// A `config.json` with a working key and `rest`, which starts with a comma.
    fn config_json(rest: &str) -> eyre::Result<String> {
        Ok(format!(
            r#"{{"key": "{}"{rest}}}"#,
            nsec(&Keys::generate())?
        ))
    }

    /// The message names one file and shows one text. Nothing else holds the two
    /// together, and holding them means loading the one from the other: a `rename` on
    /// `Credentials::key` leaves the snippet parsing and the key unbound, which every
    /// fresh install would meet as `missing configuration field "key"` after following
    /// the instructions exactly.
    #[test]
    fn the_file_the_error_names_gives_nostui_the_key_it_shows() -> eyre::Result<()> {
        let keys = Keys::generate();
        let text = EXAMPLE_SNIPPET.replace("nsec1...", &nsec(&keys)?);
        let loaded = ConfigDir::new("example")?
            .with(EXAMPLE_FILE, &text)?
            .load()?;

        assert_eq!(loaded.identity, Identity::Signer(keys));
        assert_eq!(loaded.warnings, Vec::<String>::new());

        Ok(())
    }

    #[test]
    fn a_configuration_with_only_a_key_gets_the_default_relays_and_keybindings() -> eyre::Result<()>
    {
        let loaded = ConfigDir::new("defaults")?
            .with("config.json", &config_json("")?)?
            .load()?;

        assert_eq!(loaded.config.relays.len(), 4);
        assert_eq!(
            loaded.config.keybindings.home.get(&press('q')),
            Some(&Action::Quit)
        );

        Ok(())
    }

    #[test]
    fn a_configured_keybinding_replaces_the_default_on_its_key_and_no_other() -> eyre::Result<()> {
        let loaded = ConfigDir::new("rebind")?
            .with(
                "config.json",
                &config_json(r#", "keybindings": {"Home": {"<t>": "ScrollToTop"}}"#)?,
            )?
            .load()?;
        let home = loaded.config.keybindings.home;

        assert_eq!(home.get(&press('t')), Some(&Action::ScrollToTop));
        assert_eq!(home.get(&press('f')), Some(&Action::React));

        Ok(())
    }

    /// `f` is the case that matters: with its default back on, a key that did nothing in
    /// v0.1.1 would publish a reaction.
    #[rstest]
    fn a_key_bound_to_a_retired_action_does_nothing_and_is_reported(
        #[values("Suspend", "Tick", "Render", "Resume", "Refresh", "Help")] action: &str,
    ) -> eyre::Result<()> {
        let loaded = ConfigDir::new(&format!("retired-{action}"))?
            .with(
                "config.json",
                &config_json(&format!(
                    r#", "keybindings": {{"Home": {{"<f>": "{action}"}}}}"#
                ))?,
            )?
            .load()?;

        assert_eq!(loaded.config.keybindings.home.get(&press('f')), None);
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert!(
            loaded.warnings[0].starts_with("`keybindings.Home.<f>` in ")
                && loaded.warnings[0].contains("config.json")
                && loaded.warnings[0].contains(action),
            "{:?}",
            loaded.warnings
        );
        assert_eq!(
            loaded.config.before_0_3_0,
            [format!("delete from `keybindings.Home`: <f> ({action})")]
        );

        Ok(())
    }

    /// The first is the shape v0.1.1 read and the second the one `main` read for a while.
    #[rstest]
    #[case::by_screen("styles-by-screen", r#"{"Home": {"name": "red"}}"#)]
    #[case::flat("styles-flat", r#"{"name": "red"}"#)]
    fn styles_of_any_shape_are_ignored_and_reported(
        #[case] case: &str,
        #[case] styles: &str,
    ) -> eyre::Result<()> {
        let loaded = ConfigDir::new(case)?
            .with(
                "config.json",
                &config_json(&format!(r#", "styles": {styles}"#))?,
            )?
            .load()?;

        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert!(
            loaded.warnings[0].starts_with("`styles`"),
            "{:?}",
            loaded.warnings
        );
        // 0.3.0 starts with this one.
        assert_eq!(loaded.config.before_0_3_0, Vec::<String>::new());

        Ok(())
    }

    #[rstest]
    #[case::sequence(
        "sequence",
        r#"{"Home": {"<z><x>": "Quit"}}"#,
        "`keybindings.Home.<z><x>` in ",
        "is a sequence of keys"
    )]
    #[case::unknown_screen(
        "screen",
        r#"{"Hone": {"<z>": "Quit"}}"#,
        "`keybindings.Hone`",
        "is not a screen nostui has"
    )]
    #[case::flat(
        "flat",
        r#"{"<z>": "Quit"}"#,
        "`keybindings.<z>` in ",
        "move it into `keybindings.Home`"
    )]
    #[case::unknown_action(
        "action",
        r#"{"Home": {"<z>": "Qit"}}"#,
        "`keybindings.Home.<z>` in ",
        "unknown variant `Qit`"
    )]
    #[case::action_that_is_not_a_name(
        "not-a-name",
        r#"{"Home": {"<z>": ["Quit"]}}"#,
        "`keybindings.Home.<z>`",
        "has to be the name of an action"
    )]
    #[case::unknown_key(
        "key",
        r#"{"Home": {"<hoem>": "Quit"}}"#,
        "`keybindings.Home.<hoem>` in ",
        "names a key nostui does not know: hoem"
    )]
    #[case::unpaired_bracket(
        "bracket",
        r#"{"Home": {"<z": "Quit"}}"#,
        "`keybindings.Home.<z` in ",
        "has a `<` or `>` without its pair"
    )]
    #[case::screen_that_is_not_a_table(
        "not-a-table",
        r#"{"Home": "Quit"}"#,
        "`keybindings.Home` in ",
        "has to be a table of keybindings"
    )]
    fn a_keybinding_that_would_never_work_is_refused_by_name(
        #[case] case: &str,
        #[case] keybindings: &str,
        #[case] name: &str,
        #[case] problem: &str,
    ) -> eyre::Result<()> {
        let error = ConfigDir::new(case)?
            .with(
                "config.json",
                &config_json(&format!(r#", "keybindings": {keybindings}"#))?,
            )?
            .error()?;

        assert!(
            error.starts_with(name) && error.contains(problem),
            "got: {error}"
        );

        Ok(())
    }

    #[test]
    fn privatekey_alone_signs_in_and_is_reported_as_deprecated() -> eyre::Result<()> {
        let keys = Keys::generate();
        let loaded = ConfigDir::new("privatekey")?
            .with(
                "config.json",
                &format!(r#"{{"privatekey": "{}"}}"#, nsec(&keys)?),
            )?
            .load()?;

        assert_eq!(loaded.identity, Identity::Signer(keys));
        assert_eq!(
            loaded.warnings,
            ["`privatekey` is deprecated and will be removed in 0.3.0: \
              rename it to `key`"]
        );
        assert_eq!(loaded.config.before_0_3_0, ["rename `privatekey` to `key`"]);

        Ok(())
    }

    #[test]
    fn a_privatekey_that_does_not_parse_is_an_error_under_its_own_name() -> eyre::Result<()> {
        let dir = ConfigDir::new("privatekey-typo")?
            .with("config.json", r#"{"privatekey": "nsec1typo"}"#)?;

        assert_eq!(
            dir.error()?,
            format!(
                "`privatekey` is not a valid nsec\nRead from {}",
                dir.0.join("config.json").display()
            )
        );

        Ok(())
    }

    #[test]
    fn key_wins_over_privatekey_which_is_reported() -> eyre::Result<()> {
        let keys = Keys::generate();
        let loaded = ConfigDir::new("both-keys")?
            .with(
                "config.json",
                &format!(
                    r#"{{"key": "{}", "privatekey": "{}"}}"#,
                    keys.public_key().to_bech32()?,
                    nsec(&Keys::generate())?
                ),
            )?
            .load()?;

        assert_eq!(loaded.identity, Identity::ReadOnly(keys.public_key()));
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert!(
            loaded.warnings[0].starts_with("`privatekey` is ignored"),
            "{:?}",
            loaded.warnings
        );
        // 0.3.0 starts with this one.
        assert_eq!(loaded.config.before_0_3_0, Vec::<String>::new());

        Ok(())
    }

    #[rstest]
    #[case::secret("nsec1typo", "`key` is not a valid nsec or npub")]
    #[case::public("npub1typo", "`key` is not a valid npub")]
    fn a_key_that_does_not_parse_is_an_error_even_beside_a_privatekey_that_does(
        #[case] key: &str,
        #[case] expected: &str,
    ) -> eyre::Result<()> {
        // Not named after the key, which the error must not repeat.
        let case = if key.starts_with("npub") {
            "npub-typo"
        } else {
            "key-typo"
        };
        let dir = ConfigDir::new(case)?.with(
            "config.json",
            &format!(
                r#"{{"key": "{key}", "privatekey": "{}"}}"#,
                nsec(&Keys::generate())?
            ),
        )?;

        assert_eq!(
            dir.error()?,
            format!(
                "{expected}\nRead from {}",
                dir.0.join("config.json").display()
            )
        );

        Ok(())
    }

    #[test]
    fn a_configuration_without_a_key_says_which_field_is_missing() -> eyre::Result<()> {
        let dir = ConfigDir::new("no-key")?
            .with("config.json", r#"{"kye": "nsec1typo"}"#)?
            .with("config.toml", "")?;

        assert_eq!(
            dir.error()?,
            format!(
                "`key` is not set. It takes your nsec, or an npub to start read-only\n\
                 Read from {}\nRead from {}",
                dir.0.join("config.json").display(),
                dir.0.join("config.toml").display()
            )
        );

        Ok(())
    }

    #[test]
    fn json_in_an_ini_file_is_told_from_a_key_that_is_missing() -> eyre::Result<()> {
        for (text, holds_json) in [(r#"{"key": "nsec1..."}"#, true), ("kye = nsec1", false)] {
            let error = ConfigDir::new("json-in-ini")?
                .with("config.ini", text)?
                .error()?;

            assert!(error.contains("`key` is not set"), "{error}");
            assert_eq!(error.contains("holds JSON"), holds_json, "{error}");
        }

        Ok(())
    }

    /// Editors take the schema of a JSON file from this key, inside the file.
    #[test]
    fn a_schema_key_is_accepted_without_a_warning() -> eyre::Result<()> {
        let loaded = ConfigDir::new("schema")?
            .with(
                "config.json",
                &config_json(r#", "$schema": "https://example.com/schema.json""#)?,
            )?
            .load()?;

        assert_eq!(loaded.warnings, Vec::<String>::new());

        Ok(())
    }

    #[test]
    fn config_yml_is_read_and_config_yaml_overrides_it() -> eyre::Result<()> {
        let yml = format!("key: {}\nrelays: [wss://yml]\n", nsec(&Keys::generate())?);
        let dir = ConfigDir::new("yml")?.with("config.yml", &yml)?;
        assert_eq!(dir.load()?.config.relays, ["wss://yml"]);

        let dir = dir.with("config.yaml", "relays: [wss://yaml]\n")?;
        assert_eq!(dir.load()?.config.relays, ["wss://yaml"]);

        Ok(())
    }

    #[test]
    fn a_directory_without_a_configuration_is_told_so_and_what_to_write() -> eyre::Result<()> {
        let error = ConfigDir::new("empty")?.error()?;

        assert!(
            error.starts_with("No configuration file found in ") && error.contains(EXAMPLE_SNIPPET),
            "got: {error}"
        );

        Ok(())
    }

    /// A directory under the name of a file cannot be read on any platform, and no
    /// permission is involved, so this holds for root too.
    #[test]
    fn a_file_that_cannot_be_read_is_named_rather_than_called_absent() -> eyre::Result<()> {
        let dir = ConfigDir::new("unreadable")?;
        fs::create_dir(dir.0.join("config.json5"))?;
        let error = dir.error()?;

        assert!(
            error.starts_with("Unable to read config.json5 (") && error.contains(EXAMPLE_SNIPPET),
            "got: {error}"
        );

        Ok(())
    }

    #[test]
    fn a_file_that_cannot_be_read_stops_nostui_beside_one_that_can() -> eyre::Result<()> {
        let dir = ConfigDir::new("partly-unreadable")?.with("config.json", &config_json("")?)?;
        fs::create_dir(dir.0.join("config.toml"))?;
        let error = dir.error()?;

        assert!(
            error.starts_with("Unable to read config.toml (") && !error.contains(EXAMPLE_SNIPPET),
            "got: {error}"
        );

        Ok(())
    }

    #[cfg(unix)]
    mod unix {
        use std::os::unix::fs::{symlink, PermissionsExt};

        use pretty_assertions::assert_eq;

        use super::*;

        #[test]
        fn a_symlink_to_itself_is_unreadable_and_one_to_nothing_is_absent() -> eyre::Result<()> {
            let dir = ConfigDir::new("symlinks")?;
            symlink("config.json", dir.0.join("config.json"))?;
            symlink("nothing", dir.0.join("config.toml"))?;
            let error = dir.error()?;

            assert!(
                error.starts_with("Unable to read config.json (") && !error.contains("config.toml"),
                "got: {error}"
            );

            Ok(())
        }

        /// Every combination of `r` and `x`, with a configuration in the directory and
        /// without. Looking a name up takes `x` alone, so without it nostui cannot know
        /// whether a configuration is there, and has to say that instead of either answer.
        ///
        /// Root may look anywhere, so there this has nothing to check.
        #[rstest]
        #[case(0o700, true, None)]
        #[case(0o300, true, None)]
        #[case(0o600, true, Some("Unable to read config.json5 ("))]
        #[case(0o200, true, Some("Unable to read config.json5 ("))]
        #[case(0o700, false, Some("No configuration file found in "))]
        #[case(0o300, false, Some("No configuration file found in "))]
        #[case(0o600, false, Some("Unable to read config.json5 ("))]
        #[case(0o200, false, Some("Unable to read config.json5 ("))]
        fn absent_and_out_of_reach_are_told_apart_for_every_directory_mode(
            #[case] mode: u32,
            #[case] holds_config: bool,
            #[case] expected: Option<&str>,
        ) -> eyre::Result<()> {
            let dir = ConfigDir::new(&format!("mode-{mode:o}-{holds_config}"))?;
            let dir = if holds_config {
                dir.with("config.json", &config_json("")?)?
            } else {
                dir
            };

            fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o000))?;
            let root = fs::read_dir(&dir.0).is_ok();
            fs::set_permissions(&dir.0, fs::Permissions::from_mode(mode))?;
            let result = dir.load();
            fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700))?;

            if root {
                return Ok(());
            }
            let error = result.err().map(|e| e.to_string());
            match (&error, expected) {
                (Some(error), Some(expected)) => assert!(
                    error.starts_with(expected) && error.contains(EXAMPLE_SNIPPET),
                    "got: {error}"
                ),
                _ => assert_eq!(error.as_deref(), expected),
            }

            Ok(())
        }
    }
}
