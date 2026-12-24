//! Enums in the database, spelled as on the wire.

use serde::de::{DeserializeOwned, IntoDeserializer as _};
use serde::Serialize;

/// In a query on `runs`: whether every file is in the backup. A warning alone, such as a program that
/// failed after it, takes nothing from it.
macro_rules! is_whole {
    () => {
        "(state = 'succeeded' OR (state = 'warnings'
            AND COALESCE(json_extract(stats, '$.files_skipped'), 0) = 0))"
    };
}
pub(crate) use is_whole;

/// The wire name of an enum without fields.
pub fn name<T: Serialize>(value: T) -> Result<String, sqlx::Error> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => Ok(name),
        Ok(_) => Err(sqlx::Error::Encode("not a plain enum".into())),
        Err(error) => Err(sqlx::Error::Encode(error.into())),
    }
}

pub fn parse<T: DeserializeOwned>(name: &str) -> Result<T, sqlx::Error> {
    let name: serde::de::value::StrDeserializer<'_, serde_json::Error> = name.into_deserializer();
    T::deserialize(name).map_err(|error| sqlx::Error::Decode(error.into()))
}

pub fn to_json<T: Serialize>(value: &T) -> Result<String, sqlx::Error> {
    serde_json::to_string(value).map_err(|error| sqlx::Error::Encode(error.into()))
}

pub fn from_json<T: DeserializeOwned>(text: &str) -> Result<T, sqlx::Error> {
    serde_json::from_str(text).map_err(|error| sqlx::Error::Decode(error.into()))
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::agent::Platform;
    use hangar_backup_protocol::{BackupKind, RunState};

    use super::*;

    #[test]
    fn names_are_those_of_the_wire_and_come_back() {
        assert_eq!(name(BackupKind::Differential).unwrap(), "differential");
        assert_eq!(parse::<RunState>("warnings").unwrap(), RunState::Warnings);
        assert_eq!(parse::<Platform>("macos").unwrap(), Platform::Macos);
        assert!(parse::<RunState>("other").is_err());
    }
}
