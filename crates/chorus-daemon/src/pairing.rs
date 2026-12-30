//! Remote Mobile Companion & QR-Code Pairing Manager (Phase 6).
//!
//! Provides cryptographically secure pairing handshakes, ephemeral QR tokens,
//! and device token verification for remote iOS/iPadOS companion clients.

use crate::error::{DaemonError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

fn default_attempts() -> u32 {
    5
}

/// Ephemeral pairing session waiting for mobile QR scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingSession {
    pub daemon_id: String,
    pub machine_name: String,
    pub pairing_token: String,
    pub endpoint_url: String,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default = "default_attempts")]
    pub remaining_attempts: u32,
}

/// A securely paired mobile companion device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub device_name: String,
    /// Only in the reply to the phone that just paired; blank everywhere else.
    pub auth_token: String,
    pub paired_at: u64,
    pub last_seen_at: u64,
}

impl PairingSession {
    /// The `chorus://pair` link in the QR code, for a phone that reaches this
    /// Mac at `endpoint`.
    pub fn link(&self, endpoint: &str) -> String {
        let escaped: String = endpoint
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(b).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        format!("chorus://pair?token={}&endpoint={escaped}", self.pairing_token)
    }
}

#[derive(Debug, Clone)]
pub struct PairingManager {
    inner: Arc<Mutex<PairingState>>,
    endpoint_url: Option<String>,
}

#[derive(Debug)]
struct PairingState {
    active_session: Option<PairingSession>,
    devices: HashMap<String, PairedDevice>, // device_id -> PairedDevice
    /// BLAKE3 of the device's token -> device_id. The token itself is not kept.
    token_to_device: HashMap<String, String>,
    /// Where paired devices are remembered between launches.
    store: Option<PathBuf>,
    saved_at: u64,
}

#[derive(Serialize, Deserialize)]
struct StoredDevice {
    device_id: String,
    device_name: String,
    token_hash: String,
    paired_at: u64,
    last_seen_at: u64,
}

fn hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

impl PairingState {
    fn save(&mut self) -> std::io::Result<()> {
        self.saved_at = now_secs();
        let Some(path) = &self.store else { return Ok(()) };
        let list: Vec<StoredDevice> = self
            .token_to_device
            .iter()
            .filter_map(|(token_hash, id)| {
                let d = self.devices.get(id)?;
                Some(StoredDevice {
                    device_id: id.clone(),
                    device_name: d.device_name.clone(),
                    token_hash: token_hash.clone(),
                    paired_at: d.paired_at,
                    last_seen_at: d.last_seen_at,
                })
            })
            .collect();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut o = std::fs::OpenOptions::new();
        std::os::unix::fs::OpenOptionsExt::mode(o.write(true).create(true).truncate(true), 0o600);
        std::io::Write::write_all(&mut o.open(&tmp)?, &serde_json::to_vec_pretty(&list)?)?;
        std::fs::rename(tmp, path)
    }

    fn enroll(&mut self, device_name: &str) -> Result<PairedDevice> {
        // Persistent auth bearer token.
        let now = now_secs();
        let device_id = format!("device_{}", secure_token()?);
        let auth_token = format!("cpt_{}", secure_token()?);

        let device = PairedDevice {
            device_id: device_id.clone(),
            device_name: device_name.to_string(),
            auth_token: auth_token.clone(),
            paired_at: now,
            last_seen_at: now,
        };

        let token_hash = hash(&auth_token);
        self.devices.insert(device_id.clone(), PairedDevice { auth_token: String::new(), ..device.clone() });
        self.token_to_device.insert(token_hash.clone(), device_id.clone());
        if let Err(e) = self.save() {
            self.devices.remove(&device_id);
            self.token_to_device.remove(&token_hash);
            return Err(e.into());
        }
        Ok(device)
    }
}

impl Default for PairingManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingManager {
    pub fn new() -> Self {
        Self {
            endpoint_url: None,
            inner: Arc::new(Mutex::new(PairingState {
                active_session: None,
                devices: HashMap::new(),
                token_to_device: HashMap::new(),
                store: None,
                saved_at: 0,
            })),
        }
    }

    /// Remember paired devices in `path` (hashes only, owner-readable).
    pub fn with_store(self, path: PathBuf) -> std::io::Result<Self> {
        let list: Vec<StoredDevice> = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut s = self.inner.lock().unwrap();
        s.store = Some(path);
        for d in list {
            s.token_to_device.insert(d.token_hash, d.device_id.clone());
            s.devices.insert(
                d.device_id.clone(),
                PairedDevice {
                    device_id: d.device_id,
                    device_name: d.device_name,
                    auth_token: String::new(),
                    paired_at: d.paired_at,
                    last_seen_at: d.last_seen_at,
                },
            );
        }
        drop(s);
        Ok(self)
    }

    pub fn with_endpoint(mut self, endpoint_url: Option<String>) -> Self {
        self.endpoint_url = endpoint_url;
        self
    }

    pub fn initiate_host_session(&self) -> Result<PairingSession> {
        let endpoint = self.endpoint_url.as_deref().ok_or_else(|| {
            DaemonError::InvalidRequest("HTTP pairing transport is disabled".into())
        })?;
        self.initiate_session(endpoint)
    }

    /// Initiate a new 5-minute QR pairing session.
    pub fn initiate_session(&self, endpoint_url: &str) -> Result<PairingSession> {
        let now = now_secs();
        let pairing_token = secure_token()?;
        let daemon_id = format!("chorus-{}", &pairing_token[..8]);

        let machine_name = std::env::var("USER")
            .map(|u| format!("{u}'s Mac"))
            .unwrap_or_else(|_| "macOS Host".into());

        let session = PairingSession {
            daemon_id,
            machine_name,
            pairing_token,
            endpoint_url: endpoint_url.to_string(),
            created_at: now,
            expires_at: now + 300, // 5 minutes
            remaining_attempts: 5,
        };

        let mut lock = self.inner.lock().unwrap();
        lock.active_session = Some(session.clone());
        Ok(session)
    }

    /// Complete mobile pairing with the scanned token.
    pub fn complete_pairing(&self, pairing_token: &str, device_name: &str) -> Result<PairedDevice> {
        let mut lock = self.inner.lock().unwrap();
        let now = now_secs();

        // Validate session
        let session = lock
            .active_session
            .as_mut()
            .ok_or_else(|| DaemonError::InvalidRequest("no active pairing session".into()))?;

        if now >= session.expires_at {
            lock.active_session = None;
            return Err(DaemonError::InvalidRequest(
                "pairing token has expired".into(),
            ));
        }

        if !constant_time_eq(session.pairing_token.as_bytes(), pairing_token.as_bytes()) {
            if session.remaining_attempts > 0 {
                session.remaining_attempts -= 1;
            }
            if session.remaining_attempts == 0 {
                lock.active_session = None;
                return Err(DaemonError::InvalidRequest(
                    "too many failed pairing attempts; session invalidated".into(),
                ));
            }
            return Err(DaemonError::InvalidRequest("invalid pairing token".into()));
        }

        let device = lock.enroll(device_name)?;

        // Consume one-time pairing session
        lock.active_session = None;

        Ok(device)
    }

    /// A phone the person allowed on this Mac's screen.
    pub fn admit(&self, device_name: &str) -> Result<PairedDevice> {
        self.inner.lock().unwrap().enroll(device_name)
    }

    /// Verify authorization bearer token from mobile request.
    pub fn verify_token(&self, auth_token: &str) -> Option<PairedDevice> {
        let mut lock = self.inner.lock().unwrap();
        let dev_id = lock.token_to_device.get(&hash(auth_token))?.clone();
        let now = now_secs();
        let dev = lock.devices.get_mut(&dev_id)?;
        dev.last_seen_at = now;
        let dev = dev.clone();
        // "Last used" is worth a write now and then, not one per request.
        if now.saturating_sub(lock.saved_at) >= 300 {
            let _ = lock.save();
        }
        Some(dev)
    }

    /// List all paired companion devices.
    pub fn list_devices(&self) -> Vec<PairedDevice> {
        let lock = self.inner.lock().unwrap();
        lock.devices.values().cloned().collect()
    }

    /// Revoke a paired companion device.
    pub fn revoke_device(&self, device_id: &str) -> bool {
        let mut lock = self.inner.lock().unwrap();
        let known = lock.devices.remove(device_id).is_some();
        lock.token_to_device.retain(|_, id| id != device_id);
        if known {
            let _ = lock.save();
        }
        known
    }
}

/// Use the OS entropy source; fail closed if it is unavailable.
pub(crate) fn secure_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    // SAFETY: bytes is writable for its full length, below getentropy's 256-byte limit.
    if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// This Mac's address on the network it shares with a phone: Wi-Fi or cable,
/// and only a private one, so it is never offered to the internet.
pub fn lan_address() -> Option<std::net::Ipv4Addr> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` is only read after getifaddrs filled it, and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return None;
        }
        let mut found: Vec<(u32, std::net::Ipv4Addr)> = Vec::new();
        let mut at = list;
        while let Some(i) = at.as_ref() {
            at = i.ifa_next;
            if i.ifa_addr.is_null() || i32::from((*i.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(i.ifa_name).to_string_lossy();
            // en0 and up are the hardware; bridges and tunnels are not.
            let Some(n) = name.strip_prefix("en").and_then(|n| n.parse().ok()) else { continue };
            let addr = i.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
            let ip = std::net::Ipv4Addr::from(u32::from_be(addr.sin_addr.s_addr));
            if ip.is_private() {
                found.push((n, ip));
            }
        }
        libc::freeifaddrs(list);
        found.into_iter().min().map(|(_, ip)| ip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_carries_the_address_as_one_value() {
        let s = PairingManager::new().initiate_session("x").unwrap();
        assert_eq!(
            s.link("https://192.168.1.5:47832#pin=ab&host=Mac.local"),
            format!("chorus://pair?token={}&endpoint=https%3A%2F%2F192.168.1.5%3A47832%23pin%3Dab%26host%3DMac.local", s.pairing_token)
        );
    }

    #[test]
    fn pairing_expires_at_its_deadline_and_replacement_invalidates_old_session() {
        let manager = PairingManager::new();
        let old = manager.initiate_session("http://127.0.0.1:24678").unwrap();
        let current = manager.initiate_session("http://127.0.0.1:24678").unwrap();
        assert_eq!(current.pairing_token.len(), 64);
        assert!(manager
            .complete_pairing(&old.pairing_token, "fixture")
            .is_err());
        manager
            .inner
            .lock()
            .unwrap()
            .active_session
            .as_mut()
            .unwrap()
            .expires_at = now_secs();
        assert!(manager
            .complete_pairing(&current.pairing_token, "fixture")
            .is_err());
        assert!(manager.inner.lock().unwrap().active_session.is_none());
        assert!(manager.list_devices().is_empty());
    }

    #[test]
    fn test_pairing_handshake_flow() {
        let manager = PairingManager::new();

        // 1. Host initiates session
        let session = manager.initiate_session("http://127.0.0.1:4040").unwrap();
        assert_eq!(session.endpoint_url, "http://127.0.0.1:4040");
        assert!(!session.pairing_token.is_empty());

        // 2. Reject wrong token
        let bad = manager.complete_pairing("bad_token", "iPhone 16");
        assert!(bad.is_err());

        // 3. Complete pairing successfully
        let device = manager
            .complete_pairing(&session.pairing_token, "Perth's iPhone 16 Pro")
            .expect("pairing must succeed");

        assert_eq!(device.device_name, "Perth's iPhone 16 Pro");
        assert!(device.auth_token.starts_with("cpt_"));

        // 4. Token cannot be reused (one-time use)
        let reuse = manager.complete_pairing(&session.pairing_token, "Another Phone");
        assert!(reuse.is_err());

        // 5. Verify bearer token
        let verified = manager.verify_token(&device.auth_token);
        assert!(verified.is_some());
        assert_eq!(verified.unwrap().device_id, device.device_id);

        // 6. List devices
        let devices = manager.list_devices();
        assert_eq!(devices.len(), 1);

        // 7. Revoke device
        let revoked = manager.revoke_device(&device.device_id);
        assert!(revoked);
        assert!(manager.verify_token(&device.auth_token).is_none());
    }

    #[test]
    fn pairing_attempt_budget_exhaustion_invalidates_session() {
        let manager = PairingManager::new();
        let session = manager.initiate_session("http://127.0.0.1:4040").unwrap();

        // 4 failed attempts: session still active
        for _ in 0..4 {
            let res = manager.complete_pairing("wrong_token", "Device");
            assert!(res.is_err());
            assert!(manager.inner.lock().unwrap().active_session.is_some());
        }

        // 5th failed attempt: exhausts budget and invalidates session
        let res5 = manager.complete_pairing("wrong_token", "Device");
        assert!(res5.is_err());
        let err_msg = res5.unwrap_err().to_string();
        assert!(err_msg.contains("too many failed pairing attempts"));
        assert!(manager.inner.lock().unwrap().active_session.is_none());

        // Subsequent attempt with correct token now fails because session is gone
        let res_good = manager.complete_pairing(&session.pairing_token, "Device");
        assert!(res_good.is_err());
    }
}
