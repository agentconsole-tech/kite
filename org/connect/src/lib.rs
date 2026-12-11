//! # org-connect
//!
//! Connections to things outside Kite (`plan/v2/08-org-port.md` §8.3).
//! Today: [`KeychainVault`], where secret values live (macOS Keychain, Windows
//! Credential Manager). Replaces the `local_encrypted` provider from
//! `server/src/services/secrets.ts`: the OS guards the values, so Kite holds no
//! master key. The first read by a rebuilt, unsigned dev binary can show a
//! macOS permission prompt; a signed release doesn't.
//! Also [`composio`]: the HTTP client for connected apps, [`http`]: the sender for flows,
//! [`imessage`]: this Mac's Messages for iMessage channels, and [`download`]: channel files by link.

/// Talks to Anthropic's Managed Agents API.
pub mod anthropic;
/// Talks to Composio's hosted MCP endpoint.
pub mod composio;
/// Channel attachments by link: HTTPS downloads with a size cap.
pub mod download;
/// Sends flow requests through Kite's HTTP engine.
pub mod http;
/// iMessage channels: read the Messages database, send through the Messages app.
pub mod imessage;

use keyring::Entry;
use org_core::secrets::SecretValue;
use org_engine::ports::SecretVault;

/// The Keychain's service name for org secrets.
pub const SERVICE: &str = "com.divyamverma.kite.org-secrets";

/// [`SecretVault`] on the OS credential store. Items are named `<secret id>/v<version>`.
#[derive(Debug, Clone)]
pub struct KeychainVault {
    service: String,
}

impl Default for KeychainVault {
    fn default() -> Self {
        KeychainVault {
            service: SERVICE.to_string(),
        }
    }
}

impl KeychainVault {
    /// A vault under another service name, so a live test can't touch real items.
    pub fn with_service(service: &str) -> Self {
        KeychainVault {
            service: service.to_string(),
        }
    }

    fn entry(&self, secret_id: &str, version: i64) -> Result<Entry, String> {
        Entry::new(&self.service, &format!("{secret_id}/v{version}")).map_err(|e| e.to_string())
    }
}

impl SecretVault for KeychainVault {
    fn put(&self, secret_id: &str, version: i64, value: &SecretValue) -> Result<(), String> {
        self.entry(secret_id, version)?
            .set_password(value.expose())
            .map_err(|e| e.to_string())
    }

    fn get(&self, secret_id: &str, version: i64) -> Result<Option<SecretValue>, String> {
        match self.entry(secret_id, version)?.get_password() {
            Ok(v) => SecretValue::new(v).map(Some).map_err(|e| e.to_string()),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn delete(&self, secret_id: &str, version: i64) -> Result<(), String> {
        match self.entry(secret_id, version)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// [`SecretVault`] in one JSON file (mode 0600), **for development builds only**.
///
/// Every rebuild of an unsigned dev binary has a new code signature, so macOS
/// forgets "Always Allow" and asks for the login password on the next Keychain
/// read (the Ledger anchor reads it at every start). The app picks this vault in
/// debug builds unless `KITE_KEYCHAIN=1`; release builds always use
/// [`KeychainVault`]. Values are stored in plain text: never use it in a release.
#[derive(Debug)]
pub struct FileVault {
    path: std::path::PathBuf,
    lock: std::sync::Mutex<()>,
}

impl FileVault {
    /// A vault stored at `path`; the file is created on the first write.
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
        FileVault {
            path: path.into(),
            lock: std::sync::Mutex::new(()),
        }
    }

    fn read(&self) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("dev vault is unreadable: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write(&self, map: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        let tmp = self.path.with_extension("tmp");
        let bytes = serde_json::to_vec(map).map_err(|e| e.to_string())?;
        {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
            f.write_all(&bytes).map_err(|e| e.to_string())?;
            f.sync_all().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }

    fn key(secret_id: &str, version: i64) -> String {
        format!("{secret_id}/v{version}")
    }
}

impl SecretVault for FileVault {
    fn put(&self, secret_id: &str, version: i64, value: &SecretValue) -> Result<(), String> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut map = self.read()?;
        map.insert(Self::key(secret_id, version), value.expose().into());
        self.write(&map)
    }

    fn get(&self, secret_id: &str, version: i64) -> Result<Option<SecretValue>, String> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        match self.read()?.get(&Self::key(secret_id, version)).and_then(|v| v.as_str()) {
            Some(v) => SecretValue::new(v.to_string()).map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    }

    fn delete(&self, secret_id: &str, version: i64) -> Result<(), String> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut map = self.read()?;
        if map.remove(&Self::key(secret_id, version)).is_some() {
            self.write(&map)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_vault_round_trip() {
        let dir = std::env::temp_dir().join(format!("kite-file-vault-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = FileVault::new(dir.join("vault.json"));
        assert_eq!(v.get("a", 1).unwrap(), None);
        v.put("a", 1, &SecretValue::new("one".into()).unwrap()).unwrap();
        v.put("a", 2, &SecretValue::new("two".into()).unwrap()).unwrap();
        assert_eq!(v.get("a", 1).unwrap().unwrap().expose(), "one");
        assert_eq!(v.get("a", 2).unwrap().unwrap().expose(), "two");
        v.delete("a", 1).unwrap();
        v.delete("a", 1).unwrap();
        assert_eq!(v.get("a", 1).unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("vault.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Writes one throwaway item to the real Keychain and removes it. Run with `--ignored`.
    #[test]
    #[ignore]
    fn live_round_trip() {
        let v = KeychainVault::with_service("com.divyamverma.kite.org-secrets-test");
        let id = uuid::Uuid::new_v4().to_string();
        assert_eq!(v.get(&id, 1).unwrap(), None);
        v.put(&id, 1, &SecretValue::new("dummy-value".into()).unwrap())
            .unwrap();
        assert_eq!(v.get(&id, 1).unwrap().unwrap().expose(), "dummy-value");
        v.delete(&id, 1).unwrap();
        assert_eq!(v.get(&id, 1).unwrap(), None);
        v.delete(&id, 1).unwrap();
    }
}
