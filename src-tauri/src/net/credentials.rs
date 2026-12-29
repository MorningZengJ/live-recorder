use crate::error::{AppError, AppResult};
use crate::net::ProxyScope;
use parking_lot::Mutex;
use std::collections::HashMap;

const KEYRING_SERVICE: &str = "live-recorder";

/// Storage for proxy passwords. Production uses the OS credential store; tests use
/// `MemoryStore` so they never touch real credentials.
pub trait SecretStore: Send + Sync {
    fn get(&self, scope: ProxyScope) -> Option<String>;
    fn set(&self, scope: ProxyScope, password: &str) -> AppResult<()>;
    fn delete(&self, scope: ProxyScope) -> AppResult<()>;
}

pub struct KeyringStore;

impl KeyringStore {
    fn entry(scope: ProxyScope) -> AppResult<keyring::Entry> {
        let user = format!("proxy-password:{}", scope.key());
        keyring::Entry::new(KEYRING_SERVICE, &user).map_err(|error| {
            AppError::internal(
                t!(
                    "settings_validation.proxy_credential_store_unavailable",
                    error = error.to_string()
                )
                .to_string(),
            )
        })
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, scope: ProxyScope) -> Option<String> {
        let entry = Self::entry(scope).ok()?;
        entry.get_password().ok().filter(|value| !value.is_empty())
    }

    fn set(&self, scope: ProxyScope, password: &str) -> AppResult<()> {
        let entry = Self::entry(scope)?;
        entry.set_password(password).map_err(|error| {
            AppError::internal(
                t!(
                    "settings_validation.proxy_password_save_failed",
                    error = error.to_string()
                )
                .to_string(),
            )
        })
    }

    fn delete(&self, scope: ProxyScope) -> AppResult<()> {
        let entry = Self::entry(scope)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(AppError::internal(
                t!(
                    "settings_validation.proxy_password_clear_failed",
                    error = error.to_string()
                )
                .to_string(),
            )),
        }
    }
}

/// In-memory secret store for tests.
#[derive(Default)]
pub struct MemoryStore {
    inner: Mutex<HashMap<ProxyScope, String>>,
}

impl SecretStore for MemoryStore {
    fn get(&self, scope: ProxyScope) -> Option<String> {
        self.inner.lock().get(&scope).cloned()
    }

    fn set(&self, scope: ProxyScope, password: &str) -> AppResult<()> {
        self.inner.lock().insert(scope, password.to_string());
        Ok(())
    }

    fn delete(&self, scope: ProxyScope) -> AppResult<()> {
        self.inner.lock().remove(&scope);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trips_passwords() {
        let store = MemoryStore::default();
        assert!(store.get(ProxyScope::Recording).is_none());
        store.set(ProxyScope::Recording, "secret").unwrap();
        assert_eq!(store.get(ProxyScope::Recording).as_deref(), Some("secret"));
        assert!(store.get(ProxyScope::Default).is_none());
        store.delete(ProxyScope::Recording).unwrap();
        assert!(store.get(ProxyScope::Recording).is_none());
    }
}
