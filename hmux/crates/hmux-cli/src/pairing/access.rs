//! Direct SSH access belongs to the public key across all its pairings.
use super::devices::{DeviceRegistry, DeviceRegistryLease, UNMANAGED};
use super::installer::{self, ApplyRequest, Mutation, RemoteError, SshExecInstaller};
use super::{CommandResult, InventoryHost, authorized_keys, inventory, pending_record};
use crate::CliError;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, clap::Args)]
pub(crate) struct ListArgs {
    #[arg(long)]
    inventory: Option<PathBuf>,
}

impl ListArgs {
    fn path(self) -> Result<PathBuf, CliError> {
        self.inventory
            .map_or_else(inventory::default_inventory_path, Ok)
    }
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Debug, clap::Args)]
pub(crate) struct ChangeArgs {
    #[command(flatten)]
    list: ListArgs,
    #[arg(long)]
    device_id: String,
    #[arg(long)]
    host_id: String,
    /// Require the selected server's destination SHA-256 from the time of selection.
    ///
    /// Hash compact UTF-8 JSON [host,port,user,sshConfigAlias,knownHostsName].
    /// Trim the alias. Use null for blank or missing values in the last two
    /// fields and for knownHostsName without an alias.
    #[arg(long, value_parser = parse_sha256)]
    destination_sha256: Option<String>,
    #[arg(long, value_enum)]
    set: Switch,
    #[arg(long, default_value = installer::DEFAULT_REMOTE_HMUX)]
    remote_hmux: String,
}

fn parse_sha256(value: &str) -> Result<String, &'static str> {
    if value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(value.to_owned())
    } else {
        Err("expected 64 lowercase hexadecimal digits")
    }
}

#[derive(Serialize)]
struct Access<'a> {
    id: &'a str,
    installed: bool,
    unconfirmed: bool,
    unmanaged: bool,
}

fn access<'a>(
    registry: &DeviceRegistry,
    key: authorized_keys::Key<'_>,
    host: &'a InventoryHost,
    inventory: &[InventoryHost],
) -> Access<'a> {
    let found = registry.phone_host(key, host, inventory);
    Access {
        id: &host.id,
        installed: found.is_some_and(|host| host.record.installed),
        unconfirmed: found.is_some_and(|host| !host.record.installed || !host.exact),
        unmanaged: found.is_some_and(|host| host.record.failure.as_deref() == Some(UNMANAGED)),
    }
}

pub(super) fn list(args: ListArgs) -> CommandResult {
    let hosts = inventory::load_configured_hosts(&args.path()?)?;
    let registry = DeviceRegistry::load(DeviceRegistry::default_path()?)?;
    // A first code has no device row yet. Only Hmux knows which fields make
    // up a destination, and the desktop needs no SSH credential or key path.
    let inventory = hosts
        .iter()
        .map(|host| {
            serde_json::json!({
                "id": host.id, "name": host.name, "host": host.host, "port": host.port,
                "user": host.user, "destinationSha256": host.destination_sha256(),
            })
        })
        .collect::<Vec<_>>();
    let devices = registry
        .devices()
        .iter()
        .filter_map(|device| {
            let key = device.key()?;
            let rows = hosts
                .iter()
                .map(|host| access(&registry, key, host, &hosts))
                .collect::<Vec<_>>();
            Some(serde_json::json!({"deviceId": device.device_id, "hosts": rows}))
        })
        .collect::<Vec<_>>();
    cli_println!(
        "{}",
        serde_json::json!({"schemaVersion": 1, "devices": devices, "inventory": inventory})
    )?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    Added,
    Removed,
    Unmanaged,
    ConnectionsPending,
    UpdateRequired,
    Unreachable,
    IdentityChanged,
    DestinationChanged,
    NotSent,
}

pub(super) fn change(args: ChangeArgs) -> CommandResult {
    let outcome = change_access(args)?;
    cli_println!(
        "{}",
        serde_json::json!({"schemaVersion": 1, "outcome": outcome})
    )?;
    Ok(())
}

fn change_access(args: ChangeArgs) -> Result<Outcome, CliError> {
    let registry = DeviceRegistry::acquire(DeviceRegistry::default_path()?, None)?;
    let path = args.list.path()?;
    let hosts = inventory::load_configured_hosts(&path)?;
    let host = inventory::selected_host(&hosts, &args.host_id);
    if let Some(expected) = args.destination_sha256.as_deref()
        && !host
            .as_ref()
            .is_ok_and(|host| host.destination_sha256() == expected)
    {
        return Ok(Outcome::DestinationChanged);
    }
    let host = host?;
    let entry = registry
        .devices()
        .iter()
        .find(|device| device.device_id == args.device_id)
        .ok_or_else(|| CliError("No such paired device".into()))?
        .authorized_keys_entry
        .clone();
    let home =
        dirs::home_dir().ok_or_else(|| CliError("Could not locate the home directory".into()))?;
    let installer = SshExecInstaller::new(home, args.remote_hmux, None);
    let checked = args
        .destination_sha256
        .filter(|_| matches!(args.set, Switch::On))
        .map(|digest| (path, digest));
    set(
        registry, host, &hosts, &entry, args.set, &installer, checked,
    )
}

fn set(
    registry: DeviceRegistryLease,
    host: &InventoryHost,
    inventory: &[InventoryHost],
    entry: &str,
    switch: Switch,
    installer: &SshExecInstaller,
    checked: Option<(PathBuf, String)>,
) -> Result<Outcome, CliError> {
    let (_, key) = authorized_keys::fields(entry.as_bytes())
        .ok_or_else(|| CliError("Missing paired public key".into()))?;
    // The clicked row selects a key. Only its latest pairing sets the rights
    // for a grant, even if that pairing selected no servers.
    let entry = match switch {
        Switch::On => registry
            .devices()
            .iter()
            .filter(|pairing| pairing.key() == Some(key))
            .max_by_key(|pairing| pairing.pairing_order())
            .map_or(entry, |latest| latest.authorized_keys_entry.as_str()),
        Switch::Off => entry,
    };
    if key.public_key().is_none()
        || !authorized_keys::is_restricted(entry)
        || entry.contains(['\n', '\r'])
    {
        return Err(CliError("Invalid paired key entry".into()));
    }
    let known = registry.phone_host(key, host, inventory);
    // An edited row may name a different machine. Only the saved route
    // and its recorded pin can establish absence on the old one.
    let previous = known
        .filter(|found| !found.exact && matches!(switch, Switch::Off))
        .map(|found| super::revocation_host(found.record, None));
    let host = previous.as_ref().unwrap_or(host);
    let known = known
        .filter(|found| found.exact || previous.is_some())
        .map(|found| found.record);
    let pin = known.and_then(|row| row.host_key_fingerprint.clone());
    let mut record = pending_record(host);
    record.installed = known.is_some_and(|row| row.installed);
    record.host_key_fingerprint = pin.clone();
    let mutation = match switch {
        Switch::On => Mutation::Add(pin.as_deref()),
        Switch::Off if pin.is_none() => return Ok(Outcome::IdentityChanged),
        Switch::Off => Mutation::Remove(pin.as_deref()),
    };
    let request = ApplyRequest {
        version: installer::ACCESS_VERSION,
        entry: entry.to_owned(),
        replace_only: false,
        recorded_options: registry.recorded_options(entry),
    };
    // An offline destination must not hold up the rest of a code's grants.
    // Connect without a lease, then revalidate under the lease while SSH
    // still withholds stdin. Keep it through the receipt as usual.
    let (mut lease, check) = match checked {
        Some((path, digest)) => (None, Some((registry.release(), path, digest))),
        None => (Some(registry), None),
    };
    let mut moved = false;
    let mut may_have_sent = false;
    let receipt = installer.remote(host, mutation, &request, None, &mut |observed| {
        if let Some((before, path, digest)) = &check
            && lease.is_none()
        {
            let current = DeviceRegistry::default_path()
                .and_then(|path| DeviceRegistry::acquire(path, None))
                .map_err(|e| e.0)?;
            let hosts = inventory::load_configured_hosts(path).map_err(|e| e.0)?;
            if !inventory::selected_host(&hosts, &host.id)
                .is_ok_and(|h| h.destination_sha256() == *digest)
            {
                moved = true;
                return Err("The destination changed".into());
            }
            if !pairings(before, key).eq(pairings(&current, key))
                || before.phone_host(key, host, inventory) != current.phone_host(key, host, &hosts)
            {
                return Err("The pairing changed while connecting".into());
            }
            lease = Some(current);
        }
        if matches!(switch, Switch::On) {
            if pin.as_deref().is_some_and(|expected| expected != observed) {
                return Err("The server's host key changed".into());
            }
            // Persist the revocation target while ssh still withholds stdin.
            // Losing the receipt cannot create an unrecorded installation.
            record.host_key_fingerprint = Some(observed.to_owned());
            record.failure = Some("Installation has not been confirmed".into());
            lease
                .as_mut()
                .ok_or("Missing pairing lease")?
                .set_access(key, host, &record)
                .map_err(|e| e.0)?;
        }
        may_have_sent = true;
        Ok(())
    });
    if moved {
        return Ok(Outcome::DestinationChanged);
    }
    let receipt = match receipt {
        Ok(Some(receipt)) => receipt,
        Ok(None) => return Ok(Outcome::UpdateRequired),
        Err(RemoteError::IdentityChanged(_)) => return Ok(Outcome::IdentityChanged),
        Err(RemoteError::Other(error)) => {
            if check.is_none() {
                eprintln!("{error}");
            }
            return Ok(if matches!(switch, Switch::On) && !may_have_sent {
                Outcome::NotSent
            } else {
                Outcome::Unreachable
            });
        }
    };
    let mut registry = lease.ok_or_else(|| CliError("Missing pairing lease".into()))?;
    if matches!(switch, Switch::On) || receipt.unmanaged == Some(true) {
        record.installed = true;
        record.failure = (receipt.unmanaged == Some(true)).then(|| UNMANAGED.to_owned());
        registry.set_access(key, host, &record)?;
        // Keep a personal copy visible in the registry even when On must
        // report a gateway that might still have its previous rights.
        if matches!(switch, Switch::On)
            && receipt.connections.is_some()
            && receipt.warning().is_some()
        {
            return Ok(Outcome::ConnectionsPending);
        }
        return Ok(if record.failure.is_some() {
            Outcome::Unmanaged
        } else {
            Outcome::Added
        });
    }
    record.installed = false;
    record.failure = None;
    registry.set_access(key, host, &record)?;
    Ok(if receipt.warning().is_some() {
        Outcome::ConnectionsPending
    } else {
        Outcome::Removed
    })
}

// Pairing order selects the rights to grant. Another server's receipt may
// have arrived during the handshake without changing any of these facts.
fn pairings<'a>(
    registry: &'a DeviceRegistry,
    key: authorized_keys::Key<'_>,
) -> impl Iterator<Item = (&'a str, u64, &'a str)> {
    registry
        .devices()
        .iter()
        .filter(move |d| d.key() == Some(key))
        .map(|d| {
            (
                d.device_id.as_str(),
                d.paired_at_unix_ms,
                d.authorized_keys_entry.as_str(),
            )
        })
}
