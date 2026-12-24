//! Settings with `password` and `code` beside their own fields, for what needs them only sometimes: the
//! first request goes without, and 403 `wrong_password` asks for them.

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use zeroize::Zeroizing;

/// What somebody showed again. Without `Debug`, for the password.
pub(super) struct Shown {
    pub(super) password: Option<Zeroizing<String>>,
    pub(super) code: Option<String>,
}

/// The two are taken out first, so the settings may refuse fields they do not know.
pub(super) struct Confirming<T> {
    pub(super) settings: T,
    pub(super) shown: Shown,
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Confirming<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut fields = Map::<String, Value>::deserialize(deserializer)?;
        let mut take = |name: &str| match fields.remove(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            // Without the value: it may be a secret.
            Some(_) => Err(D::Error::custom(format!("`{name}` is no text"))),
        };
        let shown = Shown {
            password: take("password")?.map(Zeroizing::new),
            code: take("code")?,
        };
        let settings = T::deserialize(Value::Object(fields));
        Ok(Self {
            settings: settings.map_err(|_| D::Error::custom("the settings do not fit"))?,
            shown,
        })
    }
}
