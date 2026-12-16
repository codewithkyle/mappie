//! API keys. They're kept in the system's own secure store (Credential
//! Manager on Windows, Keychain on macOS, the Secret Service on Linux), and
//! nowhere else: not in the settings, logs, errors or maps.
//!
//! The store can be slow, or ask for a password first, so none of this is
//! for the thread that draws the app.

use serde::{Deserialize, Serialize};

/// Whose AI the assistant uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Maker {
    Anthropic,
    OpenAi,
    Ollama,
}

impl Maker {
    pub const ALL: [Self; 3] = [Self::Anthropic, Self::OpenAi, Self::Ollama];

    /// The name its key is stored by. Ollama has none.
    fn entry(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("anthropic"),
            Self::OpenAi => Some("openai"),
            Self::Ollama => None,
        }
    }

    /// The environment variable its key is usually in.
    pub fn variable(self) -> &'static str {
        match self {
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::OpenAi => "OPENAI_API_KEY",
            Self::Ollama => "",
        }
    }
}

/// Where a key is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// In the system's secure store.
    Stored,
    /// In the maker's environment variable.
    Variable,
    Nowhere,
    /// The secure store can't be used, and this is why.
    NoStore(String),
}

impl Place {
    pub fn has_key(&self) -> bool {
        matches!(self, Self::Stored | Self::Variable)
    }
}

/// Where keys are kept.
#[derive(Clone)]
pub enum Keys {
    #[cfg_attr(test, allow(dead_code))]
    System,
    /// Tests never touch the real ones.
    #[cfg(test)]
    Memory(std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<Maker, String>>>),
}

impl Default for Keys {
    #[cfg(not(test))]
    fn default() -> Self {
        Self::System
    }

    #[cfg(test)]
    fn default() -> Self {
        Self::Memory(Default::default())
    }
}

const SERVICE: &str = "Mappie";

fn entry(maker: Maker) -> Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new(SERVICE, maker.entry().unwrap_or_default())
}

/// What went wrong, without anything from the store in it.
fn why(e: &keyring::Error) -> String {
    match e {
        keyring::Error::BadEncoding(_) => "what's stored there isn't text".into(),
        e => e.to_string(),
    }
}

impl Keys {
    /// `maker`'s key, and where it was. A stored one comes before the
    /// environment's.
    pub fn find(&self, maker: Maker) -> (Option<String>, Place) {
        let problem = match self.stored(maker) {
            Ok(Some(key)) => return (Some(key), Place::Stored),
            Ok(None) => None,
            Err(e) => Some(e),
        };
        let set = std::env::var(maker.variable())
            .ok()
            .filter(|k| matches!(self, Self::System) && !k.trim().is_empty());
        match (set, problem) {
            (Some(key), _) => (Some(key.trim().to_owned()), Place::Variable),
            (None, Some(e)) => (None, Place::NoStore(e)),
            (None, None) => (None, Place::Nowhere),
        }
    }

    fn stored(&self, maker: Maker) -> Result<Option<String>, String> {
        match self {
            Self::System => match entry(maker).and_then(|e| e.get_password()) {
                Ok(key) => Ok(Some(key)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(why(&e)),
            },
            #[cfg(test)]
            Self::Memory(keys) => Ok(keys.lock().unwrap().get(&maker).cloned()),
        }
    }

    pub fn store(&self, maker: Maker, key: &str) -> Result<(), String> {
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_graphic()) {
            return Err("That isn't a key: they're letters, digits and dashes.".into());
        }
        match self {
            Self::System => entry(maker)
                .and_then(|e| e.set_password(key))
                .map_err(|e| format!("The key couldn't be saved: {}", why(&e))),
            #[cfg(test)]
            Self::Memory(keys) => {
                keys.lock().unwrap().insert(maker, key.to_owned());
                Ok(())
            }
        }
    }

    pub fn forget(&self, maker: Maker) -> Result<(), String> {
        match self {
            Self::System => match entry(maker).and_then(|e| e.delete_credential()) {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(format!("The key couldn't be removed: {}", why(&e))),
            },
            #[cfg(test)]
            Self::Memory(keys) => {
                keys.lock().unwrap().remove(&maker);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run by hand on each system, as it uses the real store (under a name
    /// of its own): `cargo test -p mappie real_store -- --ignored`
    #[test]
    #[ignore = "uses the system's secure store"]
    fn a_key_goes_into_the_real_store_and_out_again() {
        let entry = keyring::Entry::new("Mappie test", "nobody").unwrap();
        entry.set_password("not-a-key").unwrap();
        assert_eq!(entry.get_password().unwrap(), "not-a-key");
        entry.delete_credential().unwrap();
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }

    #[test]
    fn only_keys_are_stored() {
        let keys = Keys::default();
        assert_eq!(keys.find(Maker::OpenAi), (None, Place::Nowhere));
        assert!(keys.store(Maker::OpenAi, "two words").is_err());
        assert!(keys.store(Maker::OpenAi, " ").is_err());
        keys.store(Maker::OpenAi, " abc-123\n").unwrap();
        assert_eq!(
            keys.find(Maker::OpenAi),
            (Some("abc-123".into()), Place::Stored)
        );
        assert_eq!(keys.find(Maker::Anthropic).1, Place::Nowhere);
        keys.forget(Maker::OpenAi).unwrap();
        assert!(!keys.find(Maker::OpenAi).1.has_key());
    }
}
