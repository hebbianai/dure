//! Which key belongs to which paired device, so revocation is a command.
//!
//! Losing a phone is the case this file answers. Without it, revocation is
//! "ssh into each box and grep for a key you have to recognise by sight", which
//! is not an answer — it is slow at exactly the moment speed matters, it scales
//! with the fleet, and it silently misses the server the owner forgot about.
//!
//! Pairings record the restricted entry and every host that might hold it.
//! A switch updates every pairing of that public key in one replacement.
//!
//! Hosts that *failed* to install are recorded too, with their failure. A phone
//! that reached three of four servers must still be revocable from all four,
//! because "the install failed" and "the install failed silently after
//! succeeding" are indistinguishable from the laptop a week later — and the
//! cost of attempting a removal that finds nothing is one wasted ssh.
//!
//! Nothing secret is stored: a public key, a fingerprint, and host coordinates
//! the desktop app already holds. The file is still written 0600 in a 0700
//! directory, because it is a map of which device can reach which server.

use super::entry::{AuthorizedKeyEntry, DEVICE_MARKER, KeyRefusal, PhonePublicKey};
use super::{
    HostTarget, PairingDeadline, SshInvocation, authorized_keys, inventory::InventoryHost,
};
use crate::CliError;
use fs2::FileExt as _;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Overrides where paired-device records live. Set by the tests.
pub(crate) const REGISTRY_PATH_ENV: &str = "HMUX_PAIRING_DEVICES";

const REGISTRY_VERSION: u32 = 1;

/// Stored verbatim in PairedHostRecord.failure. The access list compares the
/// whole English sentence, so changing it requires reading the old value too.
pub(super) const UNMANAGED: &str =
    "A separate entry allows this phone to connect. Remove it manually from authorized_keys.";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct PairedHostRecord {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: String,
    pub(crate) auth: String,
    pub(crate) key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ssh_config_alias: Option<String>,
    /// Endpoint identity observed by the exact SSH process before mutation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) host_key_fingerprint: Option<String>,
    pub(crate) this_laptop: bool,
    pub(crate) installed: bool,
    pub(crate) failure: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct PairedDevice {
    pub(crate) device_id: String,
    pub(crate) device_name: String,
    pub(crate) fingerprint: String,
    /// The restricted entry for this pairing, including its public key.
    pub(crate) authorized_keys_entry: String,
    pub(crate) paired_at_unix_ms: u64,
    pub(crate) hosts: Vec<PairedHostRecord>,
}

impl PairedHostRecord {
    pub(super) fn same_route(&self, host: &InventoryHost) -> bool {
        match (&host.target, self.this_laptop, &self.ssh_config_alias) {
            (HostTarget::ThisLaptop, true, None)
            | (HostTarget::Remote(SshInvocation::Explicit), false, None) => true,
            (HostTarget::Remote(SshInvocation::ConfigAlias(alias)), false, Some(saved)) => {
                alias == saved
            }
            _ => false,
        }
    }

    /// Two jump hosts can lead to different machines at the same address.
    /// Only a recorded host key can join different routes.
    pub(super) fn same_account(&self, host: &InventoryHost, pin: Option<&str>) -> bool {
        !self.this_laptop
            && self.host == host.host
            && self.port == host.port
            && self.user == host.user
            && (self.same_route(host)
                || pin.is_some_and(|pin| {
                    !pin.is_empty() && self.host_key_fingerprint.as_deref() == Some(pin)
                }))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PhoneHost<'a> {
    pub(super) record: &'a PairedHostRecord,
    pub(super) exact: bool,
}

impl PairedDevice {
    pub(super) fn new(
        device_id: String,
        device_name: String,
        key: &PhonePublicKey,
        forced_command: &str,
        paired_at: std::time::SystemTime,
        hosts: &[InventoryHost],
    ) -> Result<Self, KeyRefusal> {
        let entry = AuthorizedKeyEntry::build(key, forced_command, &device_id)?;
        Ok(Self {
            device_id,
            device_name,
            fingerprint: key.fingerprint().to_owned(),
            authorized_keys_entry: entry.line().to_owned(),
            paired_at_unix_ms: super::unix_millis(paired_at),
            hosts: hosts.iter().map(super::pending_record).collect(),
        })
    }

    /// Keep millisecond ties stable when a retry reorders the file or
    /// setting a key aside changes its registry ID.
    pub(super) fn pairing_order(&self) -> (u64, &str) {
        let original = self
            .authorized_keys_entry
            .rsplit_once(' ')
            .and_then(|(_, comment)| comment.strip_prefix(DEVICE_MARKER))
            .unwrap_or(&self.device_id);
        (self.paired_at_unix_ms, original)
    }

    /// A pin is evidence of a possible installation even without an error
    /// message. Only a successful, non-installed row with a second route
    /// to the same pinned account is just an alias association.
    pub(super) fn may_hold_key(&self, row: &PairedHostRecord) -> bool {
        if row.installed {
            return true;
        }
        let Some(pin) = row.host_key_fingerprint.as_deref() else {
            return false;
        };
        if row.failure.is_some() {
            return true;
        }
        let host = super::revocation_host(row, None);
        !self
            .hosts
            .iter()
            .any(|other| !other.same_route(&host) && other.same_account(&host, Some(pin)))
    }

    pub(super) fn key(&self) -> Option<authorized_keys::Key<'_>> {
        authorized_keys::fields(self.authorized_keys_entry.as_bytes()).map(|(_, key)| key)
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct RegistryFile {
    version: u32,
    #[serde(default)]
    devices: Vec<PairedDevice>,
}

#[derive(Debug)]
pub(crate) struct DeviceRegistry {
    path: PathBuf,
    devices: Vec<PairedDevice>,
}

/// Exclusive ownership of every destructive pairing/revoke transition.
///
/// The separate lock inode survives atomic registry replacement. Keeping this
/// value alive prevents another process from loading a stale whole-file
/// snapshot until the current fleet mutation and its final record are done.
#[derive(Debug)]
pub(crate) struct DeviceRegistryLease {
    registry: DeviceRegistry,
    _lock: File,
}

impl Deref for DeviceRegistryLease {
    type Target = DeviceRegistry;

    fn deref(&self) -> &Self::Target {
        &self.registry
    }
}

impl DeviceRegistry {
    pub(crate) fn default_path() -> Result<PathBuf, CliError> {
        if let Some(explicit) = std::env::var_os(REGISTRY_PATH_ENV) {
            return Ok(PathBuf::from(explicit));
        }
        let home = dirs::home_dir().ok_or_else(|| {
            CliError("pairing could not resolve a home directory for its device registry".into())
        })?;
        Ok(Self::path_in_home(&home))
    }

    /// Where an account whose home is `home` keeps the record.
    pub(crate) fn path_in_home(home: &Path) -> PathBuf {
        home.join(".hmux").join("paired-devices.json")
    }

    pub(crate) fn load(path: PathBuf) -> Result<Self, CliError> {
        let path = absolute_registry_path(path)?;
        let devices = match std::fs::read(&path) {
            Ok(raw) => {
                let file: RegistryFile = serde_json::from_slice(&raw).map_err(|error| {
                    CliError(format!(
                        "the paired-device registry at {} is unreadable: {error}. \
                         Move it aside to start a new one; pairing refuses to overwrite \
                         a record of which devices can reach which servers.",
                        path.display()
                    ))
                })?;
                if file.version != REGISTRY_VERSION {
                    return Err(CliError(format!(
                        "the paired-device registry at {} is version {} rather than {REGISTRY_VERSION}",
                        path.display(),
                        file.version
                    )));
                }
                file.devices
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(CliError(format!(
                    "could not read the paired-device registry at {}: {error}",
                    path.display()
                )));
            }
        };
        Ok(Self { path, devices })
    }

    pub(crate) fn acquire(
        path: PathBuf,
        deadline: Option<&dyn PairingDeadline>,
    ) -> Result<DeviceRegistryLease, CliError> {
        Self::acquire_with_wait(path, deadline, std::thread::sleep)
    }

    pub(super) fn acquire_with_wait(
        path: PathBuf,
        deadline: Option<&dyn PairingDeadline>,
        mut wait: impl FnMut(Duration),
    ) -> Result<DeviceRegistryLease, CliError> {
        let path = absolute_registry_path(path)?;
        registry_directory(&path)?;
        let lock_path = append_suffix(&path, ".lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| {
                CliError(format!(
                    "could not open the paired-device registry lock at {}: {error}",
                    lock_path.display()
                ))
            })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = lock.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        let acquired = match deadline {
            None => lock.lock_exclusive(),
            Some(deadline) => loop {
                let remaining = deadline
                    .remaining()
                    .map_err(|code| CliError(code.to_owned()))?;
                match lock.try_lock_exclusive() {
                    Err(error)
                        if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                    {
                        wait(remaining.min(Duration::from_millis(10)));
                    }
                    result => break result,
                }
            },
        };
        acquired.map_err(|error| {
            CliError(format!(
                "could not lock the paired-device registry at {}: {error}",
                path.display()
            ))
        })?;
        let registry = Self::load(path)?;
        Ok(DeviceRegistryLease {
            registry,
            _lock: lock,
        })
    }

    pub(crate) fn devices(&self) -> &[PairedDevice] {
        &self.devices
    }

    /// Send only the option fields of this public key. Never infer ownership
    /// from a comment, and never send another phone's key or its options.
    pub(super) fn recorded_options(&self, entry: &str) -> Vec<String> {
        let Some((current, key)) = authorized_keys::fields(entry.as_bytes()) else {
            return Vec::new();
        };
        let mut options = Vec::new();
        for device in &self.devices {
            let Some((field, other)) =
                authorized_keys::fields(device.authorized_keys_entry.as_bytes())
            else {
                continue;
            };
            if other != key || field == current {
                continue;
            }
            if let Ok(text) = std::str::from_utf8(field)
                && authorized_keys::restricted_options(text)
                && !options.iter().any(|option| option == text)
            {
                options.push(text.to_owned());
            }
        }
        options
    }

    /// A confirmed installation must survive to keep a shared key. A newer
    /// installation with a lost reply may already have changed its rights.
    pub(super) fn surviving_pairing(
        &self,
        withdrawing: &PairedDevice,
        host: &InventoryHost,
        pin: Option<&str>,
    ) -> Option<&PairedDevice> {
        let key = withdrawing.key()?;
        let remaining = self
            .devices
            .iter()
            .filter(|device| device.device_id != withdrawing.device_id && device.key() == Some(key))
            .flat_map(|device| device.hosts.iter().map(move |row| (device, row)))
            .filter(|(_, row)| match &host.target {
                HostTarget::ThisLaptop => row.this_laptop,
                HostTarget::Remote(_) => row.same_account(host, pin),
            });
        if !remaining.clone().any(|(_, row)| row.installed) {
            return None;
        }
        remaining
            .filter(|(device, row)| device.may_hold_key(row))
            .map(|(device, _)| device)
            .max_by_key(|device| device.pairing_order())
    }

    /// Prefer a confirmed installation over an interrupted attempt, then
    /// use pairing time, independent of the order in which retries wrote.
    /// If the inventory moved, keep the old account reachable for removal.
    pub(super) fn phone_host(
        &self,
        key: authorized_keys::Key<'_>,
        host: &InventoryHost,
        inventory: &[InventoryHost],
    ) -> Option<PhoneHost<'_>> {
        let same_id = |row: &PairedHostRecord| {
            row.id == host.id
                || inventory.iter().any(|alias| {
                    alias.id == row.id
                        && alias.host == host.host
                        && alias.port == host.port
                        && alias.user == host.user
                        && alias.target == host.target
                })
        };
        let records = self
            .devices
            .iter()
            .filter(|device| device.key() == Some(key))
            .flat_map(|device| device.hosts.iter().map(move |row| (device, row)));
        let pin = records
            .clone()
            .filter(|(_, row)| row.same_account(host, None))
            .max_by_key(|(device, row)| (row.installed, device.pairing_order()))
            .and_then(|(_, row)| row.host_key_fingerprint.as_deref());
        records
            .filter(|(device, row)| !row.this_laptop && device.may_hold_key(row))
            .filter_map(|(device, row)| {
                let exact = row.same_account(host, pin);
                let moved = !exact && same_id(row);
                let orphan = || {
                    row.host == host.host
                        && row.same_route(host)
                        && !inventory.iter().any(|other| row.same_account(other, None))
                };
                (exact || moved || orphan()).then_some((
                    (exact, moved, row.installed, device.pairing_order()),
                    PhoneHost { record: row, exact },
                ))
            })
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, host)| host)
    }

    /// Finds a device by exact id, unique id prefix, or exact name.
    ///
    /// An ambiguous prefix is an error rather than a first match: revoking the
    /// wrong phone is a silent lockout of a device the owner still has.
    pub(crate) fn find(&self, selector: &str) -> Result<&PairedDevice, CliError> {
        let mut matches: Vec<&PairedDevice> = self
            .devices
            .iter()
            .filter(|device| {
                device.device_name == selector || device.device_id.starts_with(selector)
            })
            .collect();
        if matches.iter().any(|device| device.device_id == selector) {
            matches.retain(|device| device.device_id == selector);
        }
        match matches.as_slice() {
            [single] => Ok(single),
            [] => Err(CliError(format!(
                "no paired device matches '{selector}'; `hmux pair list` shows what is paired"
            ))),
            several => Err(CliError(format!(
                "'{selector}' matches {} paired devices; use a full device id",
                several.len()
            ))),
        }
    }

    /// Writes the registry atomically, 0600 in a 0700 directory.
    fn replace(&mut self, devices: Vec<PairedDevice>) -> Result<(), CliError> {
        let directory = registry_directory(&self.path)?;
        let registry = RegistryFile {
            version: REGISTRY_VERSION,
            devices,
        };
        let encoded = serde_json::to_vec_pretty(&registry)
            .map_err(|error| CliError(format!("could not encode the device registry: {error}")))?;
        let temporary = append_suffix(&self.path, ".tmp");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| {
                CliError(format!("could not write {}: {error}", temporary.display()))
            })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|error| {
                    CliError(format!("could not secure {}: {error}", temporary.display()))
                })?;
        }
        file.write_all(&encoded).map_err(|error| {
            CliError(format!("could not write {}: {error}", temporary.display()))
        })?;
        file.sync_all().map_err(|error| {
            CliError(format!("could not sync {}: {error}", temporary.display()))
        })?;
        drop(file);
        std::fs::rename(&temporary, &self.path).map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            CliError(format!("could not update {}: {error}", self.path.display()))
        })?;
        sync_directory(&directory)?;
        self.devices = registry.devices;
        Ok(())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum RecordOutcome {
    Recorded,
    Known,
    Conflict,
}

impl DeviceRegistryLease {
    pub(super) fn release(self) -> DeviceRegistry {
        self.registry
    }

    pub(super) fn record(
        &mut self,
        device: PairedDevice,
        set_aside: Option<String>,
    ) -> Result<(RecordOutcome, bool), CliError> {
        if let Some(id) = &set_aside
            && (id == &device.device_id || self.devices().iter().any(|d| &d.device_id == id))
        {
            return Err(CliError(
                "--set-aside requires a different, unused device ID".into(),
            ));
        }
        let mut devices = self.registry.devices.clone();
        let mut moved = false;
        if let Some(existing) = devices.iter_mut().find(|d| d.device_id == device.device_id) {
            let key = device
                .key()
                .ok_or_else(|| CliError("Invalid paired key entry".into()))?;
            if existing.key() == Some(key) {
                return Ok((RecordOutcome::Known, false));
            }
            let Some(id) = set_aside else {
                return Ok((RecordOutcome::Conflict, false));
            };
            existing.device_id = id;
            moved = true;
        }
        devices.push(device);
        self.registry.replace(devices)?;
        Ok((RecordOutcome::Recorded, moved))
    }

    /// Update all pairings in one write. Retain each distinct route when
    /// a common pin is the only evidence that two aliases reach this account.
    pub(super) fn set_access(
        &mut self,
        key: authorized_keys::Key<'_>,
        host: &InventoryHost,
        record: &PairedHostRecord,
    ) -> Result<(), CliError> {
        // A pin learned just before sending identifies the new route. Its
        // pending grant cannot supersede a confirmation on another route.
        let pin = if !record.installed && record.failure.is_some() {
            None
        } else {
            record.host_key_fingerprint.as_deref()
        };
        let matches = |row: &PairedHostRecord| row.same_account(host, pin);
        let mut routes = vec![record.clone()];
        for row in self
            .devices()
            .iter()
            .filter(|device| device.key() == Some(key))
            .flat_map(|device| &device.hosts)
            .filter(|row| matches(row))
        {
            if !routes
                .iter()
                .any(|route| route.ssh_config_alias == row.ssh_config_alias)
            {
                routes.push(PairedHostRecord {
                    installed: record.installed,
                    failure: record.failure.clone(),
                    ..row.clone()
                });
            }
        }
        if !record.installed && record.failure.is_none() && routes.len() == 1 {
            routes.clear();
        }
        let mut devices = self.registry.devices.clone();
        for device in devices
            .iter_mut()
            .filter(|device| device.key() == Some(key))
        {
            device.hosts.retain(|row| !matches(row));
            device.hosts.extend_from_slice(&routes);
        }
        self.registry.replace(devices)
    }

    /// A shared key survives revoking either pairing. Keep the last
    /// confirmed pin even if the pairing that learned it is retired first.
    pub(super) fn keep_shared_pin(
        &mut self,
        key: authorized_keys::Key<'_>,
        host: &InventoryHost,
        pin: &str,
    ) -> Result<(), CliError> {
        let mut devices = self.registry.devices.clone();
        let mut changed = false;
        for device in devices
            .iter_mut()
            .filter(|device| device.key() == Some(key))
        {
            let mut shared = false;
            for row in &mut device.hosts {
                if row.installed && row.same_account(host, Some(pin)) {
                    shared = true;
                    if row.host_key_fingerprint.as_deref() != Some(pin) {
                        row.host_key_fingerprint = Some(pin.to_owned());
                        changed = true;
                    }
                }
            }
            if shared && !device.hosts.iter().any(|row| row.same_account(host, None)) {
                // Preserve the association, not another installation to revoke.
                let mut route = super::pending_record(host);
                route.failure = None;
                route.host_key_fingerprint = Some(pin.to_owned());
                device.hosts.push(route);
                changed = true;
            }
        }
        if changed {
            self.registry.replace(devices)?;
        }
        Ok(())
    }

    /// Replaces one device in memory only after the complete file is durable.
    pub(crate) fn persist(&mut self, device: &PairedDevice) -> Result<(), CliError> {
        let mut devices = self.registry.devices.clone();
        devices.retain(|existing| existing.device_id != device.device_id);
        devices.push(device.clone());
        self.registry.replace(devices)
    }

    /// Removes one device in memory only after the complete file is durable.
    pub(crate) fn forget(&mut self, device_id: &str) -> Result<(), CliError> {
        let mut devices = self.registry.devices.clone();
        devices.retain(|device| device.device_id != device_id);
        self.registry.replace(devices)
    }
}

fn registry_directory(path: &Path) -> Result<PathBuf, CliError> {
    let directory = path
        .parent()
        .ok_or_else(|| CliError("the device registry path has no parent".into()))?;
    #[cfg(unix)]
    let mut missing = Vec::new();
    #[cfg(unix)]
    {
        let mut candidate = directory;
        while !candidate.exists() {
            missing.push(candidate.to_path_buf());
            candidate = candidate.parent().ok_or_else(|| {
                CliError(format!(
                    "could not resolve an existing parent for {}",
                    directory.display()
                ))
            })?;
        }
    }
    std::fs::create_dir_all(directory)
        .map_err(|error| CliError(format!("could not create {}: {error}", directory.display())))?;
    #[cfg(unix)]
    for created in missing.iter().rev() {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(created, std::fs::Permissions::from_mode(0o700)).map_err(
            |error| CliError(format!("could not secure {}: {error}", created.display())),
        )?;
        if let Some(parent) = created.parent() {
            sync_directory(parent)?;
        }
    }
    Ok(directory.to_path_buf())
}

fn absolute_registry_path(path: PathBuf) -> Result<PathBuf, CliError> {
    if path.is_absolute() {
        return Ok(path);
    }
    std::env::current_dir()
        .map(|directory| directory.join(path))
        .map_err(|error| {
            CliError(format!(
                "could not resolve the device registry path: {error}"
            ))
        })
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut suffixed = path.as_os_str().to_os_string();
    suffixed.push(suffix);
    PathBuf::from(suffixed)
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), CliError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| CliError(format!("could not sync {}: {error}", path.display())))
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> Result<(), CliError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> PairedDevice {
        PairedDevice {
            device_id: id.into(),
            device_name: name.into(),
            fingerprint: "SHA256:abc".into(),
            authorized_keys_entry: "command=\"x\",restrict ssh-ed25519 AAAA hmux-pairing:x".into(),
            paired_at_unix_ms: 0,
            hosts: Vec::new(),
        }
    }

    #[test]
    fn a_recorded_device_survives_a_reload() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join("paired-devices.json");
        let mut registry = DeviceRegistry::acquire(path.clone(), None).unwrap();
        registry.persist(&device("d1", "kattpish phone")).unwrap();
        drop(registry);

        let reloaded = DeviceRegistry::load(path).unwrap();
        assert_eq!(reloaded.devices().len(), 1);
        assert_eq!(reloaded.find("d1").unwrap().device_name, "kattpish phone");
        assert_eq!(reloaded.find("kattpish phone").unwrap().device_id, "d1");
    }

    #[test]
    fn a_registry_from_before_endpoint_pins_still_loads() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paired-devices.json");
        std::fs::write(
            &path,
            br#"{
                "version": 1,
                "devices": [{
                    "device_id": "legacy",
                    "device_name": "old phone",
                    "fingerprint": "SHA256:abc",
                    "authorized_keys_entry": "ssh-ed25519 AAAA old",
                    "paired_at_unix_ms": 0,
                    "hosts": [{
                        "id": "build",
                        "name": "build",
                        "host": "build.example",
                        "port": 22,
                        "user": "builder",
                        "auth": "key",
                        "key_path": null,
                        "this_laptop": false,
                        "installed": true,
                        "failure": null
                    }]
                }]
            }"#,
        )
        .unwrap();

        let registry = DeviceRegistry::load(path).unwrap();
        let host = &registry.find("legacy").unwrap().hosts[0];
        assert_eq!(host.ssh_config_alias, None);
        assert_eq!(host.host_key_fingerprint, None);
    }

    #[test]
    fn an_ambiguous_selector_refuses_rather_than_revoking_the_first_match() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = DeviceRegistry::acquire(directory.path().join("r.json"), None).unwrap();
        registry.persist(&device("dev-a", "one")).unwrap();
        registry.persist(&device("dev-b", "two")).unwrap();
        let error = registry.find("dev").unwrap_err();
        assert!(error.0.contains("matches 2 paired devices"), "{}", error.0);
    }

    #[test]
    fn a_failed_write_does_not_change_the_in_memory_registry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paired-devices.json");
        let mut registry = DeviceRegistry::acquire(path.clone(), None).unwrap();
        std::fs::create_dir(&path).unwrap();

        registry.persist(&device("d1", "phone")).unwrap_err();

        assert!(registry.devices().is_empty());
    }

    #[test]
    fn one_lease_excludes_another_registry_writer() {
        use fs2::FileExt as _;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paired-devices.json");
        let lease = DeviceRegistry::acquire(path.clone(), None).unwrap();
        let contender = OpenOptions::new()
            .read(true)
            .write(true)
            .open(append_suffix(&path, ".lock"))
            .unwrap();

        assert!(contender.try_lock_exclusive().is_err());
        drop(lease);
        contender.try_lock_exclusive().unwrap();
        fs2::FileExt::unlock(&contender).unwrap();
    }

    #[test]
    fn lock_and_staging_paths_append_without_replacing_registry_extensions() {
        assert_eq!(
            append_suffix(Path::new("devices.lock"), ".lock"),
            PathBuf::from("devices.lock.lock")
        );
        assert_eq!(
            append_suffix(Path::new("devices.tmp"), ".tmp"),
            PathBuf::from("devices.tmp.tmp")
        );
    }

    #[test]
    fn relative_registry_paths_resolve_before_missing_parents_are_created() {
        assert_eq!(
            absolute_registry_path(PathBuf::from("state/devices.json")).unwrap(),
            std::env::current_dir()
                .unwrap()
                .join("state")
                .join("devices.json")
        );
    }

    #[test]
    fn a_corrupt_registry_is_refused_rather_than_overwritten() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("r.json");
        std::fs::write(&path, b"{not json").unwrap();
        let error = DeviceRegistry::load(path).unwrap_err();
        assert!(error.0.contains("refuses to overwrite"), "{}", error.0);
    }
}
