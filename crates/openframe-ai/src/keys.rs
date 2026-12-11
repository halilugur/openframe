use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use thiserror::Error;

pub const KEYCHAIN_SERVICE: &str = "openframe";

pub const KEY_NAMES: &[&str] = &[
    "anthropic",
    "openai",
    "gemini",
    "xai",
    "minimax",
    "zai",
    "openrouter",
    "custom",
    "elevenlabs",
];

#[derive(Debug, Error)]
pub enum KeyError {
    #[error("Unknown key name: {0}")]
    UnknownKey(String),

    #[error("Keyring error: {0}")]
    Keyring(String),
}

pub fn is_valid_key_name(name: &str) -> bool {
    KEY_NAMES.contains(&name)
}

pub trait KeyStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, KeyError>;
    fn set(&self, name: &str, key: &str) -> Result<(), KeyError>;
    fn delete(&self, name: &str) -> Result<bool, KeyError>;
}

/// OS Keychain store (macOS Keychain / Windows Credential Manager / Linux Secret Service) via `keyring`.
pub struct OsKeyStore {
    service: String,
}

impl Default for OsKeyStore {
    fn default() -> Self {
        Self {
            service: KEYCHAIN_SERVICE.to_string(),
        }
    }
}

impl OsKeyStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

impl KeyStore for OsKeyStore {
    fn get(&self, name: &str) -> Result<Option<String>, KeyError> {
        if !is_valid_key_name(name) {
            return Err(KeyError::UnknownKey(name.to_string()));
        }
        let entry = keyring::Entry::new(&self.service, name)
            .map_err(|e| KeyError::Keyring(e.to_string()))?;
        match entry.get_password() {
            Ok(pw) => Ok(Some(pw)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(KeyError::Keyring(e.to_string())),
        }
    }

    fn set(&self, name: &str, key: &str) -> Result<(), KeyError> {
        if !is_valid_key_name(name) {
            return Err(KeyError::UnknownKey(name.to_string()));
        }
        let entry = keyring::Entry::new(&self.service, name)
            .map_err(|e| KeyError::Keyring(e.to_string()))?;
        entry
            .set_password(key)
            .map_err(|e| KeyError::Keyring(e.to_string()))
    }

    fn delete(&self, name: &str) -> Result<bool, KeyError> {
        if !is_valid_key_name(name) {
            return Err(KeyError::UnknownKey(name.to_string()));
        }
        let entry = keyring::Entry::new(&self.service, name)
            .map_err(|e| KeyError::Keyring(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(e) => Err(KeyError::Keyring(e.to_string())),
        }
    }
}

/// In-memory key store for unit tests and headless runs without keychain access.
#[derive(Debug, Default, Clone)]
pub struct MemoryKeyStore {
    inner: Arc<RwLock<HashMap<String, String>>>,
}

impl KeyStore for MemoryKeyStore {
    fn get(&self, name: &str) -> Result<Option<String>, KeyError> {
        if !is_valid_key_name(name) {
            return Err(KeyError::UnknownKey(name.to_string()));
        }
        Ok(self.inner.read().unwrap().get(name).cloned())
    }

    fn set(&self, name: &str, key: &str) -> Result<(), KeyError> {
        if !is_valid_key_name(name) {
            return Err(KeyError::UnknownKey(name.to_string()));
        }
        self.inner
            .write()
            .unwrap()
            .insert(name.to_string(), key.to_string());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<bool, KeyError> {
        if !is_valid_key_name(name) {
            return Err(KeyError::UnknownKey(name.to_string()));
        }
        Ok(self.inner.write().unwrap().remove(name).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_key_store_crud() {
        let store = MemoryKeyStore::default();
        assert_eq!(store.get("anthropic").unwrap(), None);
        store.set("anthropic", "sk-test").unwrap();
        assert_eq!(store.get("anthropic").unwrap().as_deref(), Some("sk-test"));
        assert!(store.delete("anthropic").unwrap());
        assert_eq!(store.get("anthropic").unwrap(), None);
        assert!(store.set("invalid", "x").is_err());
    }
}
