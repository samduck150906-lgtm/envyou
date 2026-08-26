//! Persistence of [`EnvYouLocalState`] to the encrypted `enc_state.json` file.
//!
//! All data lives only on the local machine (spec §1.2 "Zero Cloud").

use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use rand::RngCore;

use crate::core::crypto::{self, MasterKey};
use crate::core::model::EnvYouLocalState;
use crate::error::{Error, Result};

/// Filename for the encrypted state, as named in the spec (§7).
pub const STATE_FILE: &str = "enc_state.json";

/// Filename for the persisted random device secret used as the last-resort
/// key-derivation material (see [`machine_id`]).
pub const DEVICE_SECRET_FILE: &str = "device_secret";

/// Filename for the local MCP audit log (JSONL; value-free — see
/// [`crate::mcp::FileAuditSink`]).
pub const AUDIT_FILE: &str = "mcp_audit.jsonl";

/// How a [`Store`] derives its encryption key.
enum KeySource {
    /// Device-bound key (SHA-256 over machine material). No user password; the
    /// file is protected against copying to another machine only.
    Device(MasterKey),
    /// User master password (Argon2id). The password is held in memory for the
    /// lifetime of the `Store` and never written to disk.
    Password(String),
}

/// A handle to the encrypted store at a fixed path, guarded by a key source.
pub struct Store {
    path: PathBuf,
    key: KeySource,
}

/// An acquired cross-process advisory lock on a [`Store`]'s file. Hold it for
/// the whole load-modify-save cycle; the OS releases the lock when this guard is
/// dropped (the underlying lock file is closed).
#[must_use = "the lock is released as soon as the guard is dropped"]
pub struct StoreLock {
    _file: fs::File,
}

impl Store {
    /// Construct a device-bound store from an explicit key (used in tests and
    /// by [`Store::open_default`]).
    pub fn new(path: impl Into<PathBuf>, key: MasterKey) -> Self {
        Self {
            path: path.into(),
            key: KeySource::Device(key),
        }
    }

    /// Construct a password-protected store. State is sealed with Argon2id +
    /// AES-256-GCM (v2 envelope). The `password` is kept only in memory.
    pub fn with_password(path: impl Into<PathBuf>, password: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            key: KeySource::Password(password.into()),
        }
    }

    /// Open the store at the default OS application-data location, deriving the
    /// master key from machine-specific material (device-bound, no password).
    ///
    /// If an existing device vault was sealed under a now-deprioritized source
    /// (e.g. the hostname, before [`machine_id`] preferred the persisted device
    /// secret), it is transparently re-keyed rather than reported as corrupt.
    pub fn open_default() -> Result<Self> {
        let dir = default_data_dir()?;
        fs::create_dir_all(&dir)?;
        let path = dir.join(STATE_FILE);
        let preferred = MasterKey::derive(machine_id().as_bytes());

        // Legacy key-derivation sources an earlier build may have sealed under,
        // in the order they used to be preferred, so an existing vault can be
        // re-keyed without data loss.
        let mut legacy: Vec<MasterKey> = Vec::new();
        if let Ok(h) = std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")) {
            let h = h.trim();
            if !h.is_empty() {
                legacy.push(MasterKey::derive(h.as_bytes()));
            }
        }
        legacy.push(MasterKey::derive(FALLBACK_MACHINE_ID.as_bytes()));

        Ok(open_device_self_healing(path, preferred, legacy))
    }

    /// Open the default-location store unlocked with a user master password.
    pub fn open_default_with_password(password: impl Into<String>) -> Result<Self> {
        let dir = default_data_dir()?;
        fs::create_dir_all(&dir)?;
        Ok(Self::with_password(dir.join(STATE_FILE), password))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Acquire an exclusive, cross-process advisory lock tied to this store's
    /// file, returning a guard that releases it on drop.
    ///
    /// The GUI process and a separate `envyou --mcp` process both do
    /// load-modify-save on the same `enc_state.json`; without a shared lock their
    /// cycles interleave and one silently overwrites the other's change (and, in
    /// the worst case, a device-keyed save lands over a just-migrated password
    /// vault). Callers hold this guard across the whole `load` … mutate … `save`
    /// so cooperating envyou processes serialize on the same file. The lock is a
    /// separate sibling `.lock` file, so it never touches the vault contents.
    pub fn lock(&self) -> Result<StoreLock> {
        use fs2::FileExt;
        let lock_path = self.path.with_extension("lock");
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false) // a zero-byte lock sentinel; never truncate it
            .open(&lock_path)?;
        file.lock_exclusive()?;
        Ok(StoreLock { _file: file })
    }

    /// Whether the on-disk vault at this path is password-protected (v2). Useful
    /// for the UI to decide between a "set password" and an "unlock" screen.
    pub fn is_locked_with_password(&self) -> Result<bool> {
        if !self.path.exists() {
            return Ok(false);
        }
        let envelope = fs::read_to_string(&self.path)?;
        crypto::is_password_protected(&envelope)
    }

    /// Load and decrypt state, returning [`EnvYouLocalState::default`] only if the
    /// file does not yet exist.
    ///
    /// A read error other than "not found" (permissions, an unavailable mount) is
    /// propagated rather than swallowed: treating a present-but-unreadable vault
    /// as an empty one would let the next `save()` overwrite the real, intact
    /// vault with near-empty state.
    pub fn load(&self) -> Result<EnvYouLocalState> {
        let envelope = match fs::read_to_string(&self.path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(EnvYouLocalState::default());
            }
            Err(e) => return Err(e.into()),
        };
        let plaintext = match &self.key {
            KeySource::Device(key) => {
                if crypto::is_password_protected(&envelope)? {
                    return Err(Error::Crypto(
                        "vault is password-protected; unlock with a master password".into(),
                    ));
                }
                crypto::decrypt(key, &envelope)?
            }
            KeySource::Password(pw) => crypto::decrypt_with_password(pw.as_bytes(), &envelope)?,
        };
        let state: EnvYouLocalState = serde_json::from_slice(&plaintext)?;
        Ok(state)
    }

    /// Encrypt and atomically persist state.
    pub fn save(&self, state: &EnvYouLocalState) -> Result<()> {
        // A device-keyed Store must never overwrite a password-protected (v2)
        // vault: a still-running `--mcp` process (opened with the device key)
        // writing over a vault the GUI just migrated to a master password would
        // silently strip the password protection. Refuse that downgrade. (This
        // is race-free when the caller holds `Store::lock` across load→save.)
        if matches!(self.key, KeySource::Device(_)) {
            if let Ok(existing) = fs::read_to_string(&self.path) {
                if crypto::is_password_protected(&existing).unwrap_or(false) {
                    return Err(Error::Crypto(
                        "refusing to overwrite a password-protected vault with a device-bound save"
                            .into(),
                    ));
                }
            }
        }
        let plaintext = serde_json::to_vec(state)?;
        let envelope = match &self.key {
            KeySource::Device(key) => crypto::encrypt(key, &plaintext)?,
            KeySource::Password(pw) => crypto::encrypt_with_password(pw.as_bytes(), &plaintext)?,
        };
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Write to a uniquely-named temp file then rename for atomicity / crash
        // safety. The temp name includes the PID and a random suffix so two
        // concurrent `save()` calls on the same path (e.g. the GUI and a
        // `--mcp` process both writing `enc_state.json`) never share a temp
        // file — with a fixed name, one writer's content could land in the
        // other's rename, silently discarding whichever write lost the race.
        let mut nonce = [0u8; 8];
        rand::thread_rng().fill_bytes(&mut nonce);
        let nonce_hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        let tmp =
            self.path
                .with_extension(format!("json.tmp.{}.{}", std::process::id(), nonce_hex));
        // Fully flush the temp file's contents to disk (`sync_all`) *before* the
        // rename, so a crash/power-loss right after the rename can't leave an
        // empty or truncated `enc_state.json` — the only copy of the vault.
        {
            use std::io::Write as _;
            let mut f = fs::File::create(&tmp)?;
            f.write_all(envelope.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &self.path)?;
        // Make the rename itself durable by fsync'ing the containing directory.
        // Best-effort and unix-only (directory fsync isn't portable to Windows);
        // the atomic rename already prevents a torn file everywhere.
        #[cfg(unix)]
        if let Some(parent) = self.path.parent() {
            if let Ok(dir) = fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
        Ok(())
    }

    /// One-time migration: read this (device-bound) vault and re-seal it under a
    /// user master password, returning the new password-protected [`Store`].
    ///
    /// Reads with the current key source, so it works whether the vault is
    /// empty (fresh default state) or already populated — no data is lost.
    ///
    /// Takes `&self` (rather than consuming it) so that if this fails partway
    /// (e.g. the write in `save` errors), the caller still holds a live,
    /// still-valid `Store` instead of having already discarded it.
    pub fn migrate_to_password(&self, password: impl Into<String>) -> Result<Store> {
        let state = self.load()?;
        let migrated = Store::with_password(self.path.clone(), password);
        migrated.save(&state)?;
        Ok(migrated)
    }

    /// Copy the current encrypted file to a sibling backup named for `label`
    /// (e.g. `enc_state.json.bak.<label>`), returning the backup path — or
    /// `Ok(None)` if there is nothing on disk to back up yet.
    ///
    /// The backup is a byte-for-byte copy of the **ciphertext envelope**, so it
    /// is exactly as encrypted as the original — no plaintext is ever written to
    /// a backup. `label` is sanitized to `[A-Za-z0-9_-]` before use, so a caller
    /// (or a value derived from untrusted input) cannot use it to escape the
    /// data directory via `..`, path separators, or NUL.
    ///
    /// Intended to be called immediately before a destructive change (e.g. an
    /// AI-approved delete) so the previous state can be recovered.
    pub fn backup(&self, label: &str) -> Result<Option<PathBuf>> {
        if !self.path.exists() {
            return Ok(None);
        }
        let bak = self
            .path
            .with_extension(format!("json.bak.{}", sanitize_label(label)));
        fs::copy(&self.path, &bak)?;
        Ok(Some(bak))
    }
}

/// Reduce an arbitrary label to a filesystem-safe token. Anything outside
/// `[A-Za-z0-9_-]` is dropped; an empty result falls back to `backup`. This is
/// what keeps [`Store::backup`] from being turned into a path-traversal
/// primitive by a hostile label.
fn sanitize_label(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "backup".to_string()
    } else {
        cleaned
    }
}

/// Default per-OS data directory for envyou.
pub fn default_data_dir() -> Result<PathBuf> {
    ProjectDirs::from("com", "envyou", "envyou")
        .map(|d| d.data_dir().to_path_buf())
        .ok_or_else(|| Error::Config("could not resolve OS data directory".into()))
}

/// The hard-coded material used only when no per-machine source and no writable
/// data directory are available (a truly locked-down / read-only environment).
const FALLBACK_MACHINE_ID: &str = "envyou-default-machine";

/// Best-effort stable machine identifier used as key-derivation material.
///
/// Order of preference:
/// 1. the platform machine id (`/etc/machine-id`, dbus) — genuinely stable;
/// 2. a **persisted random device secret** generated once per install;
/// 3. the `HOSTNAME`/`COMPUTERNAME` env var — last resort only.
///
/// The hostname used to sit *above* the persisted secret. That was a footgun:
/// `COMPUTERNAME` is always set on Windows, so the vault key was derived from
/// the (public, mutable) computer name — guessable, and renaming the PC silently
/// changed the key and locked the vault out of its own file. The same happened
/// on containers whose `HOSTNAME` churns. Preferring the persisted random secret
/// keeps the file bound to *this install* without depending on a mutable name.
pub fn machine_id() -> String {
    // 1. Stable OS machine id (Linux / many Unixes).
    for p in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(s) = fs::read_to_string(p) {
            let t = s.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    // 2. Persisted random device secret — preferred over the mutable hostname.
    if let Some(secret) = persisted_device_secret() {
        return secret;
    }
    // 3. Last resort: the hostname, if the data dir couldn't be written to.
    if let Ok(h) = std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")) {
        if !h.trim().is_empty() {
            return h.trim().to_string();
        }
    }
    FALLBACK_MACHINE_ID.to_string()
}

/// Open a device-bound store at `path`, deriving the key from `preferred`; if an
/// existing (non-password) vault won't decrypt with it, try each `legacy` key
/// (older key-derivation sources) and, on success, re-seal under `preferred` so
/// future launches are stable. This lets a build that reordered [`machine_id`]
/// transparently re-key a vault an earlier build sealed under, e.g., the
/// hostname — instead of reporting it as corrupt.
///
/// Password-protected and not-yet-created vaults are left untouched for the
/// normal load path to handle.
fn open_device_self_healing(path: PathBuf, preferred: MasterKey, legacy: Vec<MasterKey>) -> Store {
    let store = Store::new(path.clone(), preferred);
    let is_device_vault = match fs::read_to_string(&path) {
        Ok(env) => matches!(crypto::is_password_protected(&env), Ok(false)),
        Err(_) => false, // missing or unreadable — nothing to heal here
    };
    if !is_device_vault || store.load().is_ok() {
        return store;
    }
    for key in legacy {
        let legacy_store = Store::new(path.clone(), key);
        if let Ok(state) = legacy_store.load() {
            // Re-seal under the preferred key. If that write fails (e.g. a
            // read-only dir), keep operating under the working legacy key for
            // this session rather than returning a store that can't decrypt.
            if store.save(&state).is_ok() {
                return store;
            }
            return legacy_store;
        }
    }
    store
}

/// Read (or lazily create) a random 32-byte device secret stored as hex in the
/// app data directory. Returns `None` if the data directory is unavailable or
/// unwritable.
fn persisted_device_secret() -> Option<String> {
    let dir = default_data_dir().ok()?;
    let path = dir.join(DEVICE_SECRET_FILE);
    if let Ok(existing) = fs::read_to_string(&path) {
        let t = existing.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    fs::create_dir_all(&dir).ok()?;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let secret: String = bytes.iter().map(|b| format!("{b:02x}")).collect();

    // Create exclusively (fails if the file already exists) so two processes
    // racing on first launch can't each "win" with a different secret — the
    // loser would otherwise derive a `MasterKey` from a secret that never
    // makes it to disk, and fail to decrypt its own save on the next launch.
    use std::io::Write;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut f) => {
            f.write_all(secret.as_bytes()).ok()?;
            Some(secret)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Another process created it first between our read and write —
            // use what it actually persisted, not our discarded secret.
            let existing = fs::read_to_string(&path).ok()?;
            let t = existing.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{EnvVariable, ProjectItem};

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join(STATE_FILE), MasterKey::derive(b"test"));

        let mut state = EnvYouLocalState::default();
        let mut p = ProjectItem::new("api", "#000080", "2026-06-02");
        p.variables.push(EnvVariable {
            key: "DATABASE_URL".into(),
            value: "postgres://localhost/db".into(),
            comment: Some("primary db".into()),
            is_masked: true,
        });
        state.projects.push(p);

        store.save(&state).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(state, loaded);
    }

    #[test]
    fn on_disk_file_is_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join(STATE_FILE), MasterKey::derive(b"test"));
        let mut state = EnvYouLocalState::default();
        let mut p = ProjectItem::new("api", "#000080", "2026-06-02");
        p.variables.push(EnvVariable {
            key: "SECRET".into(),
            value: "plaintext-should-not-appear".into(),
            comment: None,
            is_masked: true,
        });
        state.projects.push(p);
        store.save(&state).unwrap();

        let raw = fs::read_to_string(store.path()).unwrap();
        assert!(!raw.contains("plaintext-should-not-appear"));
        assert!(raw.contains("AES-256-GCM"));
    }

    #[test]
    fn missing_file_yields_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join(STATE_FILE), MasterKey::derive(b"k"));
        assert_eq!(store.load().unwrap(), EnvYouLocalState::default());
    }

    #[test]
    fn load_propagates_read_errors_other_than_not_found() {
        // A path that exists but is a *directory* is present-yet-unreadable as a
        // file; `load()` must surface an error, not silently return an empty
        // vault (which a later save could then use to clobber the real file).
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf(), MasterKey::derive(b"k"));
        assert!(
            store.load().is_err(),
            "reading a directory-as-file must error, not yield default state"
        );
    }

    #[test]
    fn self_healing_open_rekeys_legacy_device_vault() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);

        // A vault sealed by an older build under the (legacy) hostname key.
        let legacy_key = MasterKey::derive(b"old-hostname");
        let legacy = Store::new(&path, legacy_key);
        let mut state = EnvYouLocalState::default();
        state.settings.global_hotkey = "Ctrl+Alt+Z".into();
        legacy.save(&state).unwrap();

        // The now-preferred key can't open it yet.
        let preferred_material = b"persisted-device-secret";
        assert!(Store::new(&path, MasterKey::derive(preferred_material))
            .load()
            .is_err());

        // Self-healing open reads it via the legacy key and re-seals it.
        let healed = open_device_self_healing(
            path.clone(),
            MasterKey::derive(preferred_material),
            vec![MasterKey::derive(b"old-hostname")],
        );
        assert_eq!(healed.load().unwrap().settings.global_hotkey, "Ctrl+Alt+Z");

        // A fresh store using only the preferred key now opens it — it was re-keyed.
        let reopened = Store::new(&path, MasterKey::derive(preferred_material))
            .load()
            .unwrap();
        assert_eq!(reopened.settings.global_hotkey, "Ctrl+Alt+Z");
    }

    #[test]
    fn lock_serializes_read_modify_write_across_handles() {
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join(STATE_FILE));

        // Seed a project with a counter variable "N" = 0.
        let seed = Store::new(path.as_ref().clone(), MasterKey::derive(b"k"));
        let mut st = EnvYouLocalState::default();
        let mut p = ProjectItem::new("p", "#000080", "now");
        let pid = p.id.clone();
        p.variables.push(EnvVariable {
            key: "N".into(),
            value: "0".into(),
            comment: None,
            is_masked: false,
        });
        st.projects.push(p);
        seed.save(&st).unwrap();

        // Two independent Store handles (as two processes would have) each do
        // lock → load → increment → save. With the lock, every increment is
        // atomic across handles, so the total is exactly iters*2; without it,
        // interleaved load-modify-save cycles would lose updates.
        let iters: i64 = 40;
        let spawn = |path: Arc<std::path::PathBuf>, pid: String| {
            std::thread::spawn(move || {
                let store = Store::new(path.as_ref().clone(), MasterKey::derive(b"k"));
                for _ in 0..iters {
                    let _lock = store.lock().unwrap();
                    let mut s = store.load().unwrap();
                    let v = s
                        .project_mut(&pid)
                        .unwrap()
                        .variables
                        .iter_mut()
                        .find(|v| v.key == "N")
                        .unwrap();
                    let n: i64 = v.value.parse().unwrap();
                    v.value = (n + 1).to_string();
                    store.save(&s).unwrap();
                }
            })
        };
        let t1 = spawn(Arc::clone(&path), pid.clone());
        let t2 = spawn(Arc::clone(&path), pid.clone());
        t1.join().unwrap();
        t2.join().unwrap();

        let n: i64 = seed
            .load()
            .unwrap()
            .project(&pid)
            .unwrap()
            .variables
            .iter()
            .find(|v| v.key == "N")
            .unwrap()
            .value
            .parse()
            .unwrap();
        assert_eq!(
            n,
            iters * 2,
            "lock must serialize read-modify-write across handles"
        );
    }

    #[test]
    fn concurrent_writes_to_different_keys_both_survive() {
        use std::sync::Arc;
        // The realistic GUI-vs-`--mcp` collision: two processes each add their
        // own variable at the same moment. A lost update here is silent — the
        // user just never sees the key they saved — so pin it.
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join(STATE_FILE));

        let seed = Store::new(path.as_ref().clone(), MasterKey::derive(b"k"));
        let mut st = EnvYouLocalState::default();
        let p = ProjectItem::new("p", "#000080", "now");
        let pid = p.id.clone();
        st.projects.push(p);
        seed.save(&st).unwrap();

        let writer = |path: Arc<std::path::PathBuf>, pid: String, prefix: &'static str| {
            std::thread::spawn(move || {
                let store = Store::new(path.as_ref().clone(), MasterKey::derive(b"k"));
                for i in 0..25 {
                    let _lock = store.lock().unwrap();
                    let mut s = store.load().unwrap();
                    s.project_mut(&pid).unwrap().variables.push(EnvVariable {
                        key: format!("{prefix}_{i}"),
                        value: format!("v{i}"),
                        comment: None,
                        is_masked: false,
                    });
                    store.save(&s).unwrap();
                }
            })
        };
        let t1 = writer(Arc::clone(&path), pid.clone(), "GUI");
        let t2 = writer(Arc::clone(&path), pid.clone(), "MCP");
        t1.join().unwrap();
        t2.join().unwrap();

        let vars = seed
            .load()
            .unwrap()
            .project(&pid)
            .unwrap()
            .variables
            .clone();
        for i in 0..25 {
            assert!(
                vars.iter().any(|v| v.key == format!("GUI_{i}")),
                "lost GUI write GUI_{i}"
            );
            assert!(
                vars.iter().any(|v| v.key == format!("MCP_{i}")),
                "lost MCP write MCP_{i}"
            );
        }
        assert_eq!(vars.len(), 50, "exactly both writers' keys, no duplicates");
    }

    #[test]
    fn save_leaves_no_temp_file_behind() {
        // `save` writes a temp sibling then renames. A temp file left in the
        // data dir would accumulate plaintext-sized encrypted copies of the
        // vault, so the rename must actually consume it.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let store = Store::new(path.clone(), MasterKey::derive(b"k"));
        store.save(&EnvYouLocalState::default()).unwrap();
        store.save(&EnvYouLocalState::default()).unwrap();

        let strays: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".tmp."))
            .collect();
        assert!(strays.is_empty(), "temp files left behind: {strays:?}");
        assert!(store.load().is_ok(), "vault must still decrypt");
    }

    #[test]
    fn truncated_vault_is_an_error_not_an_empty_state() {
        // A crash mid-write (or any corruption) must surface as an error. If it
        // silently loaded as the default empty state, the next save would
        // overwrite the user's real data with nothing.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let store = Store::new(path.clone(), MasterKey::derive(b"k"));

        let mut st = EnvYouLocalState::default();
        st.projects.push(ProjectItem::new("p", "#000080", "now"));
        store.save(&st).unwrap();

        let full = fs::read_to_string(&path).unwrap();
        for corrupt in ["", "{", &full[..full.len() / 2]] {
            fs::write(&path, corrupt).unwrap();
            assert!(
                store.load().is_err(),
                "corrupt vault must not load as empty state (input len {})",
                corrupt.len()
            );
        }
    }

    #[test]
    fn device_save_refuses_to_clobber_password_vault() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);

        // A password (v2) vault exists on disk.
        Store::with_password(&path, "pw")
            .save(&EnvYouLocalState::default())
            .unwrap();
        let before = fs::read_to_string(&path).unwrap();

        // A device-keyed save must refuse rather than strip the password.
        let device = Store::new(&path, MasterKey::derive(b"device"));
        assert!(device.save(&EnvYouLocalState::default()).is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before,
            "password vault must be left intact"
        );
    }

    #[test]
    fn self_healing_open_leaves_password_vault_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);

        // A password-protected (v2) vault.
        let pw_store = Store::with_password(&path, "correct horse battery staple");
        pw_store.save(&EnvYouLocalState::default()).unwrap();
        let before = fs::read_to_string(&path).unwrap();

        // Opening device-mode must not rewrite or damage it; the returned device
        // store simply can't read it (caller handles the password path).
        let healed = open_device_self_healing(
            path.clone(),
            MasterKey::derive(b"device-key"),
            vec![MasterKey::derive(b"legacy")],
        );
        assert!(
            healed.load().is_err(),
            "device store can't read a password vault"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before,
            "password vault must be left byte-for-byte untouched"
        );
    }

    #[test]
    fn settings_changes_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join(STATE_FILE), MasterKey::derive(b"test"));

        let mut state = EnvYouLocalState::default();
        state.settings.always_on_top = false;
        state.settings.mask_sensitive_data = false;
        state.settings.global_hotkey = "Ctrl+Alt+V".into();
        store.save(&state).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(loaded.settings, state.settings);
        assert!(!loaded.settings.always_on_top);
        assert_eq!(loaded.settings.global_hotkey, "Ctrl+Alt+V");
    }

    #[test]
    fn password_store_round_trips_and_stays_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let store = Store::with_password(&path, "correct horse battery staple");

        let mut state = EnvYouLocalState::default();
        let mut p = ProjectItem::new("api", "#000080", "now");
        p.variables.push(EnvVariable {
            key: "SECRET".into(),
            value: "must-not-appear-on-disk".into(),
            comment: None,
            is_masked: true,
        });
        state.projects.push(p);
        store.save(&state).unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("must-not-appear-on-disk"));
        assert!(
            raw.contains("argon2id"),
            "v2 envelope should record the kdf"
        );
        assert!(store.is_locked_with_password().unwrap());
        assert_eq!(store.load().unwrap(), state);
    }

    #[test]
    fn wrong_master_password_cannot_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        Store::with_password(&path, "right")
            .save(&EnvYouLocalState::default())
            .unwrap();

        let wrong = Store::with_password(&path, "wrong");
        assert!(
            wrong.load().is_err(),
            "wrong password must not decrypt the vault"
        );
    }

    #[test]
    fn device_store_refuses_password_protected_vault() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        Store::with_password(&path, "pw")
            .save(&EnvYouLocalState::default())
            .unwrap();

        // A device-bound Store must not silently succeed on a password vault;
        // it should signal that a password unlock is required.
        let device = Store::new(&path, MasterKey::derive(b"machine"));
        let err = device.load().unwrap_err();
        assert!(err.to_string().contains("password-protected"));
    }

    #[test]
    fn backup_copies_encrypted_state_and_restores() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let key = MasterKey::derive(b"machine");
        let store = Store::new(&path, key.clone());

        let mut state = EnvYouLocalState::default();
        let mut p = ProjectItem::new("api", "#000080", "now");
        p.variables.push(EnvVariable {
            key: "SECRET".into(),
            value: "backup-should-stay-encrypted".into(),
            comment: None,
            is_masked: true,
        });
        state.projects.push(p);
        store.save(&state).unwrap();

        let bak = store
            .backup("2026-07-14T00-00-00Z")
            .unwrap()
            .expect("backup path");
        assert!(bak.exists(), "backup file must exist");

        // The backup is ciphertext — no plaintext value leaks into it.
        let raw = fs::read_to_string(&bak).unwrap();
        assert!(!raw.contains("backup-should-stay-encrypted"));
        assert!(raw.contains("AES-256-GCM"));

        // And it decrypts (same key) back to the exact prior state — i.e. it is a
        // usable restore point.
        let restored = Store::new(&bak, key).load().unwrap();
        assert_eq!(restored, state);
    }

    #[test]
    fn concurrent_saves_never_corrupt_the_file() {
        use std::thread;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let key = MasterKey::derive(b"machine");
        // Seed a valid file so every writer is racing on an existing target.
        Store::new(&path, key.clone())
            .save(&EnvYouLocalState::default())
            .unwrap();

        // Many threads hammer the same path. The unique-temp-name + atomic-rename
        // save must leave a whole, decryptable file no matter who wins each race
        // (last-writer-wins is fine; a torn/half-written file is not).
        let mut handles = Vec::new();
        for i in 0..8 {
            let path = path.clone();
            let key = key.clone();
            handles.push(thread::spawn(move || {
                let store = Store::new(&path, key);
                let mut st = EnvYouLocalState::default();
                st.projects
                    .push(ProjectItem::new(format!("p{i}"), "#008080", "now"));
                for _ in 0..25 {
                    store.save(&st).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        // The final file must still decrypt to a valid single-project state.
        let loaded = Store::new(&path, key).load().unwrap();
        assert_eq!(loaded.projects.len(), 1);
    }

    #[test]
    fn backup_is_noop_when_no_file_yet() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join(STATE_FILE), MasterKey::derive(b"k"));
        assert!(store.backup("x").unwrap().is_none());
    }

    #[test]
    fn backup_label_cannot_escape_the_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let store = Store::new(&path, MasterKey::derive(b"k"));
        store.save(&EnvYouLocalState::default()).unwrap();

        // A hostile label with traversal + separators must be sanitized so the
        // backup stays a sibling of the state file inside the data dir.
        let bak = store.backup("../../etc/passwd\0evil").unwrap().unwrap();
        assert_eq!(
            bak.parent(),
            path.parent(),
            "backup must remain in the data directory"
        );
        let name = bak.file_name().unwrap().to_string_lossy();
        assert!(!name.contains(".."));
        assert!(!name.contains('/'));
        assert!(!name.contains('\\'));
    }

    #[test]
    fn migration_from_device_to_password_preserves_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);

        // Start as a device-bound vault with real data.
        let device = Store::new(&path, MasterKey::derive(b"machine"));
        let mut state = EnvYouLocalState::default();
        state
            .projects
            .push(ProjectItem::new("api", "#000080", "now"));
        device.save(&state).unwrap();

        // Migrate to a master password; data must survive and now be v2.
        let secured = device.migrate_to_password("hunter2").unwrap();
        assert!(secured.is_locked_with_password().unwrap());
        assert_eq!(secured.load().unwrap(), state);

        // Re-opening with the same password works; a fresh device store does not.
        assert_eq!(
            Store::with_password(&path, "hunter2").load().unwrap(),
            state
        );
        assert!(Store::new(&path, MasterKey::derive(b"machine"))
            .load()
            .is_err());
    }
}
