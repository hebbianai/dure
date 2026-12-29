use crate::backend_log::event::{FileStep, OwnFile};
use crate::backend_log::record_file_failed;
use crate::{ControlPlaneError, ensure_owner_subdirectory, owner_file, private_record};
use dure_phone_hub::app_host::app_data::MOVED_SUFFIX;
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::identity::{self, CERTIFICATE_FILE, HubCertificate, IdentityError};
use dure_phone_hub::listener::{ServerConfig, server_config};
use dure_private_files::Entry;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) const DIRECTORY: &str = dure_phone_hub::devices::HOME_DIRECTORY;
const LOCK_FILE: &str = "phone-hub.lock";
const STAGING_DIRECTORY: &str = ".phone-hub.adopting";
const MINTING_DIRECTORY: &str = ".phone-hub.minting";
const KEY: &str = "hub-certificate-key.der";
const SERVER_ID: &str = "hub-server-id";
const DEVICES: &str = "hub-devices.json";
const RECORD: &str = "hub-autostart.json";
/// Beside the record: there was no phone when this home's list was last read.
/// Then a list that is gone, or can't be read, holds none either, and what was
/// turned off with the last phone stays off (#2485). A file of its own: an older
/// backend refuses a record with a field it doesn't know.
const NO_PHONE: &str = "hub-no-phone.json";
const NO_PHONE_VERSION: u16 = 1;
/// Beside the home: the fingerprints of the identities Start over set aside
/// here. Only these prove that a team organization this device founded at
/// another identity was hosted by this home once (#1422).
const RETIRED: &str = "phone-hub-retired.json";
const RETIRED_VERSION: u16 = 1;
/// The most set-aside identities a home remembers, the newest.
const MAX_RETIRED: usize = 64;

/// The files an identity is made of, and the app's record of what was on.
const IDENTITY_FILES: [&str; 4] = [CERTIFICATE_FILE, KEY, SERVER_ID, DEVICES];

/// The app's record (`src-tauri/src/hub/autostart.rs`) is version 1; the
/// moved one is version 2, with what only this host needs.
const APP_RECORD_VERSION: u16 = 1;
const HOST_RECORD_VERSION: u16 = 2;

/// Where the phone hub's identity lives once this backend hosts it:
/// `<DURE_HOME>/phone-hub/`, and the lock that lets one process host it.
///
/// # One writer
///
/// Only the holder of the host lock (`<DURE_HOME>/phone-hub.lock`) reads or
/// writes the directory, and only the holder dials the relay with its
/// identity. The relay keeps the *last* registration per `server_id`, so two
/// processes holding one identity would take the phones from each other
/// without either noticing: the lock makes that impossible instead of
/// unlikely.
///
/// # Moving the app's identity here
///
/// The desktop app kept the identity in its app data directory. [`adopt`]
/// moves it here as one step, so paired phones keep their pin and their
/// tokens:
///
/// - every file is written into a staging directory first, owner-only and
///   durable, and the staging directory becomes `phone-hub/` with one
///   `rename`. A crash leaves either no home or a whole one, never half an
///   identity;
/// - the app's own copies are then renamed, not deleted, to names an older
///   app does not load ([`MOVED_SUFFIX`]);
/// - a home that already holds a *different* identity is kept as it is, and
///   both are reported ([`Adoption::Conflict`]): the person chooses, nothing
///   is overwritten.
///
/// # Never minted, never restored from a copy
///
/// Opening the home fails closed: a missing file is reported, never
/// re-minted, since a new identity is a hub no paired phone can pin. The
/// record ([`HostRecord`]) names the directory it was written in, so a copied
/// or restored `DURE_HOME` does not take the relay route on its own
/// ([`HomeIdentity::is`]).
///
/// # Whose home it is
///
/// A home is an app channel's, whose app is its screen, or a full Host's own
/// hub's, which no app is the screen of (#2247). The record keeps which
/// ([`HomeOwner`]), and a home never changes from one to the other.
#[derive(Clone)]
pub(crate) struct HubHome {
    dure_home: PathBuf,
    /// Its device list, the one this process reads and writes, however often the
    /// home is read anew: it also knows the removals that could not be saved
    /// ([`DeviceRegistry::is_saved`]), and connections from before check it too.
    pub(crate) devices: Arc<DeviceRegistry>,
}

/// Held while this process hosts the identity. Dropping it lets the next
/// host start.
#[derive(Debug)]
pub(crate) struct HostLock {
    _file: File,
}

/// What this host restores and remembers. The app's record carried the LAN
/// address it listened on; this host is reached through the relay alone.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct HostRecord {
    pub(crate) hub_autostart_version: u16,
    /// The relay to register with, from the first pairing on. Its link runs while
    /// a phone may come.
    pub(crate) relay_endpoint: Option<String>,
    /// The app channel whose identity this is, the one that may later attach
    /// to the hub as its screen; [`HOST_OWNER`] for a full Host's own hub.
    /// Read through [`HostRecord::owner`].
    owner_channel: String,
    /// The directory this record was written in.
    pub(crate) home: HomeIdentity,
}

/// What a full Host's own hub's record keeps where an app's keeps its
/// channel. No app channel is named so (`[a-z0-9-]`), so no app attaches as
/// its screen, and a backend that predates it hosts it as nobody's app's.
const HOST_OWNER: &str = "@host";

/// Whose home it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HomeOwner {
    /// An app channel's: its app attaches as the hub's screen.
    App(String),
    /// A full Host's own hub's (#2247): no app is its screen, and phones
    /// pair with it by the codes a computer draws there over SSH.
    Host,
}

impl HomeOwner {
    fn of_record(owner_channel: &str) -> Self {
        if owner_channel == HOST_OWNER {
            Self::Host
        } else {
            Self::App(owner_channel.to_string())
        }
    }

    fn recorded(&self) -> &str {
        match self {
            Self::App(channel) => channel,
            Self::Host => HOST_OWNER,
        }
    }

    /// The app channel whose app may attach as the hub's screen.
    pub(crate) fn screen_channel(&self) -> Option<&str> {
        match self {
            Self::App(channel) => Some(channel),
            Self::Host => None,
        }
    }

    pub(crate) fn is_host(&self) -> bool {
        matches!(self, Self::Host)
    }

    /// The home of the app channel `channel`, when it is a channel's name.
    pub(crate) fn app(channel: String) -> Option<Self> {
        dure_app::is_app_channel_name_v1(&channel).then_some(Self::App(channel))
    }
}

impl HostRecord {
    pub(crate) fn owner(&self) -> HomeOwner {
        HomeOwner::of_record(&self.owner_channel)
    }
}

/// A directory, as a record names the one it was written in.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct HomeIdentity {
    /// Written for the backends that compare it, and compared by none since:
    /// a volume gets its device number when it is mounted, and macOS may give
    /// the same one another number at the next boot.
    pub(crate) device: u64,
    pub(crate) inode: u64,
}

impl HomeIdentity {
    /// Whether this names `directory`: by its inode alone, which a restart
    /// does not change. A copy on the same volume never gets it, and one
    /// elsewhere hardly ever. A disk cloned block by block, or a snapshot of
    /// the volume, keeps it: two hubs then share one identity, which the
    /// redial waits are for (`relay_dial::redial`, #1428).
    pub(super) fn is(self, directory: HomeIdentity) -> bool {
        self.inode == directory.inode
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Retired {
    retired_version: u16,
    fingerprints: Vec<String>,
}

#[derive(Deserialize)]
struct AppRecord {
    hub_autostart_version: u16,
    #[serde(default)]
    relay_endpoint: Option<String>,
}

/// The identity this host serves with.
pub(crate) struct HostedIdentity {
    pub(crate) directory: PathBuf,
    pub(crate) certificate: Arc<HubCertificate>,
    /// What serves with that certificate.
    pub(crate) tls: Arc<ServerConfig>,
    pub(crate) server_id: String,
    pub(crate) registry: Arc<DeviceRegistry>,
    /// What to restore. None when nothing was turned on, or when the record
    /// was written in another directory than this one (a copied home).
    pub(crate) record: Option<HostRecord>,
    /// The record was written elsewhere: this home is a copy.
    pub(crate) copied: bool,
    /// Whose home its record names, also for a copy: a copy is turned on
    /// only as the kind of home it was.
    pub(crate) owner: Option<HomeOwner>,
}

/// What the home holds.
pub(crate) enum HomeState {
    /// Nothing was moved here yet.
    Absent,
    Hosted(Box<HostedIdentity>),
    /// The home is incomplete or unreadable. The host stops and says why.
    Broken(String),
}

/// What moving the app's identity here did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Adoption {
    Moved,
    /// The home already holds this identity: the app's copies are renamed.
    AlreadyHere,
    /// The app has no identity to move.
    NothingToMove,
    /// The home holds another identity. Both are kept as they are.
    Conflict {
        home_fingerprint: String,
        app_fingerprint: String,
    },
}

impl HubHome {
    pub(crate) fn in_dure_home(dure_home: &Path) -> Self {
        Self {
            dure_home: dure_home.to_path_buf(),
            devices: Arc::new(DeviceRegistry::new(&dure_home.join(DIRECTORY))),
        }
    }

    pub(crate) fn dure_home(&self) -> &Path {
        &self.dure_home
    }

    pub(crate) fn directory(&self) -> PathBuf {
        self.dure_home.join(DIRECTORY)
    }

    pub(crate) fn lock_file(&self) -> PathBuf {
        self.dure_home.join(LOCK_FILE)
    }

    /// Whether the desktop app has used this Dure home, on any channel.
    pub(crate) fn app_has_used(&self) -> Result<bool, ControlPlaneError> {
        Ok(dure_session_runtime::app_instance_marker::app_has_used(
            &self.dure_home,
        )?)
    }

    /// Hold this identity, unless another process hosts it: then None.
    ///
    /// It never waits for the other process. A wait would sit in a thread no
    /// task can cancel, and a backend whose hub waits there could not exit
    /// (#1750): the caller tries again at its own pace instead.
    pub(crate) fn try_lock_host(&self) -> Result<Option<HostLock>, ControlPlaneError> {
        let file = owner_file(&self.lock_file())?;
        loop {
            match fs2::FileExt::try_lock_exclusive(&file) {
                Ok(()) => return Ok(Some(HostLock { _file: file })),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if private_record::lock_contended(&error) => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Hold this identity, in a test in which no other backend hosts it. A
    /// process another test forks holds the lock's descriptor until it
    /// executes, so the lock may be taken for a moment: this tries for a while.
    #[cfg(test)]
    pub(crate) fn lock_host_in_test(&self) -> HostLock {
        for _ in 0..400 {
            if let Some(lock) = self.try_lock_host().expect("the host lock opens") {
                return lock;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("another process hosts the phone hub");
    }

    /// What the home holds now.
    pub(crate) fn state(&self, _lock: &HostLock) -> HomeState {
        let directory = self.directory();
        match fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return HomeState::Absent,
            Err(error) => return HomeState::Broken(error.to_string()),
            Ok(_) => {}
        }
        match open(&directory, &self.devices) {
            Ok(hosted) => HomeState::Hosted(Box::new(hosted)),
            Err(detail) => HomeState::Broken(detail),
        }
    }

    /// Move the app's identity from `app_data` here, as one step.
    pub(crate) fn adopt(
        &self,
        _lock: &HostLock,
        app_data: &Path,
        owner_channel: &str,
    ) -> Result<Adoption, ControlPlaneError> {
        #[cfg(windows)]
        check_identity_files(app_data)?;
        let app_certificate = match identity::load_certificate(app_data) {
            Ok(certificate) => Some(certificate),
            Err(IdentityError::Missing(_)) => None,
            Err(error) => return Err(ControlPlaneError::Message(error.to_string())),
        };
        // From the read of the device list to the rename of the app's copy. A
        // revoke the app wrote in between would be renamed aside while this
        // home kept the older list, and the revoked token would work again.
        let _writer = app_certificate
            .is_some()
            .then(|| DeviceRegistry::new(app_data).writer())
            .transpose()
            .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        let directory = self.directory();
        if directory.exists() {
            #[cfg(windows)]
            check_identity_files(&directory)?;
            let home_certificate = identity::load_certificate(&directory)
                .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
            let Some(app_certificate) = app_certificate else {
                return Ok(Adoption::AlreadyHere);
            };
            let same_server = identity::load_server_id(app_data).ok()
                == identity::load_server_id(&directory).ok();
            if app_certificate.der != home_certificate.der || !same_server {
                return Ok(Adoption::Conflict {
                    home_fingerprint: home_certificate.fingerprint(),
                    app_fingerprint: app_certificate.fingerprint(),
                });
            }
            rename_app_copies(app_data)?;
            return Ok(Adoption::AlreadyHere);
        }
        let Some(certificate) = app_certificate else {
            return Ok(Adoption::NothingToMove);
        };
        let server_id = identity::load_server_id(app_data)
            .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        let devices = match fs::read(app_data.join(DEVICES)) {
            Ok(devices) => Some(devices),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let relay_endpoint = fs::read(app_data.join(RECORD))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AppRecord>(&bytes).ok())
            .filter(|record| record.hub_autostart_version == APP_RECORD_VERSION)
            .and_then(|record| record.relay_endpoint);
        self.install(
            &certificate,
            &server_id,
            devices,
            relay_endpoint,
            &HomeOwner::App(owner_channel.to_string()),
        )?;
        rename_app_copies(app_data)?;
        Ok(Adoption::Moved)
    }

    /// Mint a new identity here, for a home with none and no app identity to
    /// move: the person turned the hub on for the first time. Never called to
    /// replace an identity that went missing ([`HomeState::Broken`]).
    pub(crate) fn create(
        &self,
        _lock: &HostLock,
        owner: &HomeOwner,
    ) -> Result<(), ControlPlaneError> {
        if self.directory().exists() {
            return Err(ControlPlaneError::Invalid(
                "the phone hub's home already holds an identity",
            ));
        }
        let scratch = self.fresh_subdirectory(MINTING_DIRECTORY)?;
        let minted = identity::load_or_create_certificate(&scratch).and_then(|certificate| {
            identity::load_or_create_server_id(&scratch).map(|server_id| (certificate, server_id))
        });
        fs::remove_dir_all(&scratch)?;
        let (certificate, server_id) =
            minted.map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        self.install(&certificate, &server_id, None, None, owner)
    }

    /// Set a broken home aside and begin a new one. What is left of the old one
    /// stays readable beside it: nothing is deleted. Its phones have to pair
    /// again, since nothing here can prove to them that this is the same hub.
    /// The identity set aside is remembered as retired here when this home
    /// installed it there (`installed_fingerprint`); its key need not be
    /// readable. A home that is a link to another, or a copy of one, proves
    /// nothing, and nothing is remembered of it.
    pub(crate) fn start_over(
        &self,
        lock: &HostLock,
        owner: &HomeOwner,
    ) -> Result<(), ControlPlaneError> {
        let aside = (1..)
            .map(|number| self.dure_home.join(format!("{DIRECTORY}.broken-{number}")))
            .find(|aside| fs::symlink_metadata(aside).is_err())
            .ok_or(ControlPlaneError::Invalid(
                "no name is left for the broken home",
            ))?;
        let retiring = installed_fingerprint(&self.directory());
        fs::rename(self.directory(), aside)?;
        // Only once it no longer runs here: a retired identity's foundings
        // may be forgotten on this computer at once. One not remembered is
        // only not proven, and the new home is made all the same.
        if let Some(fingerprint) = retiring
            && let Err(error) = self.retire(lock, fingerprint)
        {
            record_file_failed(OwnFile::RetiredIdentity, FileStep::Write, &error);
        }
        self.create(lock, owner)
    }

    /// The fingerprints of the identities Start over set aside here, oldest
    /// first. None when they can't be read: nothing is proven then.
    pub(crate) fn retired(&self, _lock: &HostLock) -> Vec<String> {
        private_record::read(&self.dure_home.join(RETIRED))
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Retired>(&bytes).ok())
            .filter(|retired| retired.retired_version == RETIRED_VERSION)
            .map(|retired| retired.fingerprints)
            .unwrap_or_default()
    }

    /// Adds `fingerprint` to the identities set aside here, owner-only, as one
    /// write: the oldest go past `MAX_RETIRED`. A list that is there but
    /// can't be read is left as it is, never written over.
    fn retire(&self, _lock: &HostLock, fingerprint: String) -> Result<(), ControlPlaneError> {
        let mut fingerprints = match private_record::read(&self.dure_home.join(RETIRED))? {
            None => Vec::new(),
            Some(bytes) => {
                serde_json::from_slice::<Retired>(&bytes)
                    .ok()
                    .filter(|retired| retired.retired_version == RETIRED_VERSION)
                    .ok_or(ControlPlaneError::Invalid(
                        "the identities set aside here are not a list this host reads",
                    ))?
                    .fingerprints
            }
        };
        if fingerprints.contains(&fingerprint) {
            return Ok(());
        }
        fingerprints.push(fingerprint);
        let past = fingerprints.len().saturating_sub(MAX_RETIRED);
        fingerprints.drain(..past);
        private_record::write(
            &self.dure_home.join(RETIRED),
            &Retired {
                retired_version: RETIRED_VERSION,
                fingerprints,
            },
        )
    }

    /// Write an identity into a staging directory, owner-only and durable,
    /// then make it the home with one `rename`.
    fn install(
        &self,
        certificate: &HubCertificate,
        server_id: &str,
        devices: Option<Vec<u8>>,
        relay_endpoint: Option<String>,
        owner: &HomeOwner,
    ) -> Result<(), ControlPlaneError> {
        let staging = self.fresh_subdirectory(STAGING_DIRECTORY)?;
        private_record::write_bytes(&staging.join(CERTIFICATE_FILE), &certificate.der)?;
        private_record::write_bytes(&staging.join(KEY), &certificate.private_key_der)?;
        private_record::write_bytes(&staging.join(SERVER_ID), server_id.as_bytes())?;
        private_record::write_bytes(
            &staging.join(DEVICES),
            &devices.unwrap_or_else(|| b"{\"hub_devices_version\":1,\"devices\":[]}\n".to_vec()),
        )?;
        // `rename` keeps the inode, so the record names the home it becomes.
        private_record::write(
            &staging.join(RECORD),
            &HostRecord {
                hub_autostart_version: HOST_RECORD_VERSION,
                relay_endpoint,
                owner_channel: owner.recorded().to_string(),
                home: home_identity(&staging)?,
            },
        )?;
        private_record::sync_directory(&staging)?;
        fs::rename(&staging, self.directory())?;
        private_record::sync_directory(&self.dure_home)?;
        Ok(())
    }

    /// An owner-only directory under `DURE_HOME`, emptied of what a crash
    /// left in it.
    fn fresh_subdirectory(&self, name: &str) -> Result<PathBuf, ControlPlaneError> {
        let path = self.dure_home.join(name);
        if path.exists() {
            #[cfg(windows)]
            crate::assert_owner_directory(&path)?;
            fs::remove_dir_all(&path)?;
        }
        Ok(ensure_owner_subdirectory(&self.dure_home, name)?)
    }

    /// Whether this home notes that it had no phone ([`NO_PHONE`]).
    pub(crate) fn notes_no_phone(&self) -> bool {
        fs::symlink_metadata(self.directory().join(NO_PHONE)).is_ok()
    }

    /// Note that this home has no phone, or that it has one.
    pub(crate) fn note_no_phone(
        &self,
        _lock: &HostLock,
        no_phone: bool,
    ) -> Result<(), ControlPlaneError> {
        let note = self.directory().join(NO_PHONE);
        if no_phone {
            let said = serde_json::json!({ "no_phone_version": NO_PHONE_VERSION });
            return private_record::write(&note, &said);
        }
        match fs::remove_file(&note) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Remember the relay this host registers with, or that it is off. The
    /// record makes this directory the hub's home. It keeps the owner it
    /// names; a home without a record, such as a copy, is `owner`'s.
    pub(crate) fn remember_relay(
        &self,
        _lock: &HostLock,
        hosted: &HostedIdentity,
        relay_endpoint: Option<String>,
        owner: &HomeOwner,
    ) -> Result<HostRecord, ControlPlaneError> {
        let owner = hosted
            .record
            .as_ref()
            .map_or_else(|| owner.clone(), HostRecord::owner);
        let record = HostRecord {
            hub_autostart_version: HOST_RECORD_VERSION,
            relay_endpoint,
            owner_channel: owner.recorded().to_string(),
            home: home_identity(&hosted.directory)?,
        };
        private_record::write(&hosted.directory.join(RECORD), &record)?;
        Ok(record)
    }
}

/// The identity and device readers open files by name. Refuse a Windows
/// link, junction or exposed file before handing them the directory. Missing
/// entries stay for each reader to interpret, including a missing app home.
#[cfg(windows)]
fn check_identity_files(directory: &Path) -> io::Result<()> {
    match Entry::kept_at(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(entry) if !entry.is_link() && entry.metadata().is_dir() && entry.owner_only() => {}
        Ok(entry) => return Err(private_record::refusal(directory, &entry)),
        Err(error) => return Err(error),
    }
    for name in IDENTITY_FILES.into_iter().chain([RECORD]) {
        let path = directory.join(name);
        match Entry::kept_at(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(entry) if private_record::private_file(&entry) => {}
            Ok(entry) => return Err(private_record::refusal(&path, &entry)),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn open(directory: &Path, devices: &Arc<DeviceRegistry>) -> Result<HostedIdentity, String> {
    crate::assert_owner_directory(directory).map_err(|error| error.to_string())?;
    #[cfg(windows)]
    check_identity_files(directory).map_err(|error| error.to_string())?;
    let certificate = identity::load_certificate(directory).map_err(|error| error.to_string())?;
    // One that can't serve would leave every phone out with nothing said.
    let tls = server_config(&certificate)
        .map_err(|error| format!("The saved certificate can't be used: {error}"))?;
    let server_id = identity::load_server_id(directory).map_err(|error| error.to_string())?;
    devices
        .recorded()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| IdentityError::Missing(DEVICES).to_string())?;
    let record = match private_record::read(&directory.join(RECORD)) {
        Ok(Some(bytes)) => Some(
            serde_json::from_slice::<HostRecord>(&bytes)
                .ok()
                .filter(|record| record.hub_autostart_version == HOST_RECORD_VERSION)
                .ok_or_else(|| format!("{RECORD} is not a record this host reads"))?,
        ),
        Ok(None) => None,
        Err(error) => return Err(error.to_string()),
    };
    let here = home_identity(directory).map_err(|error| error.to_string())?;
    let copied = record.as_ref().is_some_and(|record| !record.home.is(here));
    Ok(HostedIdentity {
        directory: directory.to_path_buf(),
        certificate: Arc::new(certificate),
        tls,
        server_id,
        registry: Arc::clone(devices),
        owner: record.as_ref().map(HostRecord::owner),
        record: record.filter(|_| !copied),
        copied,
    })
}

/// The fingerprint of the identity in `directory` when this home installed
/// it there: a real owner-only directory, not a link, whose record names
/// this very directory, and a certificate that can be read; its key need
/// not be. Nothing otherwise: a link to another home, or a copy of one,
/// proves nothing.
fn installed_fingerprint(directory: &Path) -> Option<String> {
    let before = Entry::at(directory).ok()?;
    crate::assert_owner_directory(directory).ok()?;
    let record = private_record::read(&directory.join(RECORD))
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<HostRecord>(&bytes).ok())
        .filter(|record| record.hub_autostart_version == HOST_RECORD_VERSION)?;
    let der = private_record::read(&directory.join(CERTIFICATE_FILE))
        .ok()
        .flatten()
        .filter(|der| !der.is_empty())?;
    // Not a link, the same directory as before the reads, and the one its
    // record names: one look at the name itself.
    let after = Entry::at(directory).ok()?;
    let here = HomeIdentity::of(&after).ok()?;
    (after.metadata().is_dir()
        && !after.is_link()
        && before.id() == after.id()
        && record.home.is(here))
    .then(|| identity::fingerprint_of_der(&der))
}

pub(super) fn home_identity(directory: &Path) -> Result<HomeIdentity, ControlPlaneError> {
    #[cfg(unix)]
    return HomeIdentity::of(&Entry::behind(directory)?);
    #[cfg(windows)]
    {
        let entry = Entry::at(directory)?;
        if entry.is_link() || !entry.metadata().is_dir() || !entry.owner_only() {
            return Err(ControlPlaneError::Invalid(
                "The hub home must be a private folder.",
            ));
        }
        HomeIdentity::of(&entry)
    }
}

impl HomeIdentity {
    fn of(entry: &Entry) -> Result<Self, ControlPlaneError> {
        Ok(Self {
            device: entry.id().volume,
            inode: entry.id().file.try_into().map_err(|_| {
                ControlPlaneError::Invalid(
                    "The hub folder's file number does not fit its identity record.",
                )
            })?,
        })
    }
}

/// Rename the app's copies to names no app loads, so an older app that
/// starts later mints a new identity rather than hosting this one too.
fn rename_app_copies(app_data: &Path) -> Result<(), ControlPlaneError> {
    for file in IDENTITY_FILES.iter().chain([&RECORD]) {
        let from = app_data.join(file);
        match fs::rename(&from, app_data.join(format!("{file}{MOVED_SUFFIX}"))) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    private_record::sync_directory(app_data)?;
    Ok(())
}

#[cfg(test)]
/// The host lock of `dure_home`, which no other backend holds in the test.
pub(crate) fn host_lock(dure_home: &std::path::Path) -> HostLock {
    HubHome::in_dure_home(dure_home).lock_host_in_test()
}
