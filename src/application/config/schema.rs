//! The JSON Schema editors check a configuration against.
//!
//! nostui never reads it, so it is generated here, in the tests, and nothing of it is in
//! the binary. What is committed is what a configuration's `$schema` points at.

use std::collections::BTreeMap;

use schemars::{generate::SchemaSettings, JsonSchema};
use serde_json::Value;

use super::{keybindings::Action, Config, Credentials};

const SCHEMA_FILE: &str = ".config/config.schema.json";

/// What one configuration file may hold.
///
/// `Config` and `Credentials` are the types that read it, so a field added to either is
/// in the schema. The rest is what `Config::read` handles by hand and has no type for.
#[derive(JsonSchema)]
#[schemars(
    title = "nostui configuration",
    description = "Configuration of nostui, a TUI client for Nostr.",
    deny_unknown_fields
)]
#[allow(dead_code)]
struct ConfigFile {
    #[schemars(rename = "$schema", default, description = "The schema of this file.")]
    schema: String,
    #[schemars(flatten)]
    credentials: Credentials,
    #[schemars(flatten)]
    config: Config,
    #[schemars(
        default,
        description = "Keybindings of each screen, merged on top of the defaults."
    )]
    keybindings: Screens,
    #[schemars(
        default,
        description = "Has no effect and is ignored. Delete it.",
        extend("deprecated" = true, "deprecationMessage" = "Has no effect and is ignored. Delete it.")
    )]
    styles: BTreeMap<String, Value>,
}

#[derive(Default, JsonSchema)]
#[schemars(deny_unknown_fields)]
#[allow(dead_code)]
struct Screens {
    #[schemars(
        rename = "Home",
        default,
        description = "An action for each key, written like `<Ctrl-p>`."
    )]
    home: BTreeMap<String, Action>,
}

/// Draft 7 because editors support it in full, and later drafts only in part.
fn generate() -> Value {
    SchemaSettings::draft07()
        .into_generator()
        .into_root_schema_for::<ConfigFile>()
        .to_value()
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::path::Path;

    use color_eyre::eyre::Result;
    use pretty_assertions::assert_eq;

    use super::*;

    /// Compared as JSON rather than as text, which a checkout may give other line endings.
    #[test]
    fn the_committed_schema_is_the_one_the_types_generate() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(SCHEMA_FILE);
        let generated = generate();
        if env::var_os("NOSTUI_UPDATE_SCHEMA").is_some() {
            fs::write(
                &path,
                format!("{}\n", serde_json::to_string_pretty(&generated)?),
            )?;
        }
        let committed: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;

        assert_eq!(
            committed, generated,
            "{SCHEMA_FILE} is out of date: run `just schema`"
        );

        Ok(())
    }
}
