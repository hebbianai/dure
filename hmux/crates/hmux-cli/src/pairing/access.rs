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
    #[arg(long, value_enum)]
    set: Switch,
    #[arg(long, default_value = installer::DEFAULT_REMOTE_HMUX)]
    remote_hmux: String,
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
        serde_json::json!({"schemaVersion": 1, "devices": devices})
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
    NotSent,
}

pub(super) fn change(args: ChangeArgs) -> CommandResult {
    let mut registry = DeviceRegistry::acquire(DeviceRegistry::default_path()?, None)?;
    let hosts = inventory::load_configured_hosts(&args.list.path()?)?;
    let host = inventory::selected_host(&hosts, &args.host_id)?;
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
    let outcome = set(&mut registry, host, &hosts, &entry, args.set, &installer)?;
    cli_println!(
        "{}",
        serde_json::json!({"schemaVersion": 1, "outcome": outcome})
    )?;
    Ok(())
}

fn set(
    registry: &mut DeviceRegistryLease,
    host: &InventoryHost,
    inventory: &[InventoryHost],
    entry: &str,
    switch: Switch,
    installer: &SshExecInstaller,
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
    let mut may_have_sent = false;
    let receipt = installer.remote(host, mutation, &request, None, &mut |observed| {
        if matches!(switch, Switch::On) {
            if pin.as_deref().is_some_and(|expected| expected != observed) {
                return Err("The server's host key changed".into());
            }
            // Persist the revocation target while ssh still withholds stdin.
            // Losing the receipt cannot create an unrecorded installation.
            record.host_key_fingerprint = Some(observed.to_owned());
            record.failure = Some("Installation has not been confirmed".into());
            registry.set_access(key, host, &record).map_err(|e| e.0)?;
        }
        may_have_sent = true;
        Ok(())
    });
    let receipt = match receipt {
        Ok(Some(receipt)) => receipt,
        Ok(None) => return Ok(Outcome::UpdateRequired),
        Err(RemoteError::IdentityChanged(_)) => return Ok(Outcome::IdentityChanged),
        Err(RemoteError::Other(error)) => {
            eprintln!("{error}");
            return Ok(if matches!(switch, Switch::On) && !may_have_sent {
                Outcome::NotSent
            } else {
                Outcome::Unreachable
            });
        }
    };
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
