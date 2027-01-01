//! Only the system store holds the index. A writable preferences file must
//! never be enough to grant a project access, even by restoring an old copy.

use super::{oauth, relay::Project, ConnectionIdV1, Service};
use crate::app_sign_in::SystemSignIns;
use crate::keystore::Item;
use dure_app::app_sign_in::relay::{
    valid_tool_name, MAX_CUSTOM_ACCOUNTS, MAX_ISSUE_ACCOUNTS, MAX_MAIL_ACCOUNTS,
};
use dure_app::app_sign_in::{Retention, SignIn, SignInStore, StoreError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroizing;

pub(super) const STORAGE: &str = "storage";
pub(super) type Result<T> = std::result::Result<T, &'static str>;

// Keychain item names are public attributes. A name alone must never
// authorize a read or delete. Bind the private index to the high-entropy
// credential bytes, which only this signed app can read without a prompt.
#[derive(Clone, Serialize, Deserialize)]
struct Credential {
    id: ConnectionIdV1,
    binding: [u8; 32],
}

impl Credential {
    fn new(id: ConnectionIdV1, bytes: &[u8]) -> Self {
        let binding = Sha256::new()
            .chain_update(b"dure-mail-credential-v1")
            .chain_update(id.as_str())
            .chain_update(bytes)
            .finalize()
            .into();
        Self { id, binding }
    }

    fn load<S: Vault>(&self, store: &S) -> Result<Option<S::Token>> {
        match store.load(&self.id) {
            Ok(bytes) if Self::new(self.id.clone(), &bytes).binding == self.binding => {
                Ok(Some(bytes))
            }
            Err(StoreError::Missing) => Ok(None),
            _ => Err(STORAGE),
        }
    }

    fn remove<S: Vault>(&self, store: &S) -> Result<()> {
        if self.load(store)?.is_some() {
            SignIn::saved(self.id.clone())
                .disconnect(store)
                .map_err(|_| STORAGE)?;
        }
        Ok(())
    }
}

// The enclosing account binds the rule to a single connection. Never
// persist the service's description, schema, arguments or result here.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    pub id: String,
    pub project: Project,
    pub tool: String,
    pub digest: [u8; 32],
}

// A newer desktop may impose a condition this version cannot enforce.
// Drop just that rule, leaving other rules and sign-ins readable.
fn understood_rules<'de, D: serde::Deserializer<'de>>(
    data: D,
) -> std::result::Result<Vec<Rule>, D::Error> {
    let data = serde_json::Value::deserialize(data)?;
    let serde_json::Value::Array(items) = data else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter_map(|item| serde_json::from_value::<Rule>(item).ok())
        // A live rule must also be addressable by Remove in Settings.
        .filter(|rule| ConnectionIdV1::parse(&rule.id).is_some() && valid_tool_name(&rule.tool))
        .collect())
}

// A future condition on one grant must neither broaden that grant nor
// prevent the desktop from opening unrelated accounts.
fn understood_servers<'de, D: serde::Deserializer<'de>>(
    data: D,
) -> std::result::Result<Vec<super::server::Grant>, D::Error> {
    let serde_json::Value::Array(items) = serde_json::Value::deserialize(data)? else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Account {
    // In-flight operations belong to a grant, not its rotating access token.
    // A fresh sign-in or project edit replaces the grant in this process.
    #[serde(skip)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Service::is_mail")]
    pub service: Service,
    pub id: ConnectionIdV1,
    // A rotated grant can outlive the old one even if the store is locked.
    #[serde(skip)]
    renewal: Option<Zeroizing<Vec<u8>>>,
    credential: Credential,
    pub name: String,
    pub address: String,
    pub projects: BTreeSet<Project>,
    // Old readers can drop this field. They must never see it as a local grant.
    #[serde(
        default,
        deserialize_with = "understood_servers",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub servers: Vec<super::server::Grant>,
    #[serde(
        default,
        deserialize_with = "understood_rules",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub rules: Vec<Rule>,
    pub needs_sign_in: bool,
    pub temporary: bool,
    pub removing: bool,
    pub revoked: bool,
    #[serde(skip)]
    pub unsaved: bool,
}

impl Account {
    fn retain_granted_rules(&mut self) {
        self.rules.retain(|rule| {
            self.service == Service::Custom
                && !self.removing
                && !self.needs_sign_in
                && self.projects.contains(&rule.project)
        });
    }

    pub fn renewal_pending(&self) -> bool {
        self.renewal.is_some()
    }

    pub fn permits(&self, service: Service, project: &Project) -> bool {
        self.service == service && self.active() && self.projects.contains(project)
    }

    pub fn allows(
        &self,
        service: Service,
        project: &Project,
        server: Option<&super::server::Server>,
    ) -> bool {
        self.service == service && self.active() && self.granted(project, server)
    }

    // An expired sign-in still has a grant to show in About. It cannot
    // be used for a call until active() also succeeds.
    pub fn granted(&self, project: &Project, server: Option<&super::server::Server>) -> bool {
        match server {
            None => self.projects.contains(project),
            Some(key) => self
                .servers
                .iter()
                .any(|g| &g.server == key && &g.project == project),
        }
    }

    pub fn rule(&self, project: &Project, tool: &str) -> Option<&Rule> {
        self.rules
            .iter()
            .find(|r| &r.project == project && r.tool == tool)
    }

    pub fn active(&self) -> bool {
        !self.unsaved
            && !self.removing
            && !self.needs_sign_in
            && (!self.projects.is_empty() || !self.servers.is_empty())
    }

    pub fn label(&self) -> String {
        if self.service == Service::Custom {
            oauth::custom::parse_custom_address(&self.address)
                .map(|(_, host)| host)
                .unwrap_or_else(|_| self.name.clone())
        } else if self.name == self.address {
            self.name.clone()
        } else {
            format!("{} <{}>", self.name, self.address)
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Index {
    // Private to these two slots. A generation number alone cannot
    // distinguish our interrupted cleanup from an unrelated item.
    lineage: [u8; 16],
    generation: u64,
    accounts: Vec<Account>,
    // Previous credentials awaiting cleanup after a successful reconnect.
    retired: Vec<Credential>,
}

impl Index {
    fn clear_previous(&self, store: &impl Vault) -> Result<()> {
        let slot = self.generation.is_multiple_of(2);
        if let Some(old) = store.index(slot)? {
            if old.lineage != self.lineage || old.generation.checked_add(1) != Some(self.generation)
            {
                return Err(STORAGE);
            }
            store.clear_index(slot)?;
        }
        Ok(())
    }
}

pub(super) trait Vault: SignInStore<Token = Zeroizing<Vec<u8>>> {
    fn temporary_only(&self) -> bool;
    fn index(&self, slot: bool) -> Result<Option<Index>>;
    fn add_index(&self, slot: bool, index: &Index) -> Result<()>;
    fn clear_index(&self, slot: bool) -> Result<()>;
}

impl Vault for SystemSignIns {
    fn temporary_only(&self) -> bool {
        self.store().is_ok_and(|store| store.absent())
    }
    fn index(&self, slot: bool) -> Result<Option<Index>> {
        match self
            .store()
            .and_then(|store| store.read(Item::MailIndex(slot)).map_err(Into::into))
        {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| STORAGE),
            Err(StoreError::Missing) => Ok(None),
            Err(_) => Err(STORAGE),
        }
    }

    fn add_index(&self, slot: bool, index: &Index) -> Result<()> {
        let bytes = serde_json::to_vec(index).map_err(|_| STORAGE)?;
        self.store()
            .map_err(|_| STORAGE)?
            .add(Item::MailIndex(slot), &bytes)
            .map_err(|_| STORAGE)
    }

    fn clear_index(&self, slot: bool) -> Result<()> {
        self.store()
            .map_err(|_| STORAGE)?
            .remove(Item::MailIndex(slot))
            .map_err(|_| STORAGE)
    }
}

pub(super) struct Accounts<S: Vault> {
    store: S,
    current: Index,
    temporary: BTreeMap<ConnectionIdV1, SignIn<S>>,
    available: bool,
    pub last_revision: u64,
}

fn random_id() -> Result<ConnectionIdV1> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| STORAGE)?;
    ConnectionIdV1::parse(&format!("{:032x}", u128::from_le_bytes(bytes))).ok_or(STORAGE)
}

impl<S: Vault> Accounts<S> {
    pub fn open(store: S) -> Result<Self> {
        // A locked store is not an empty one. Never cache a failed read.
        let available = !store.temporary_only();
        let mut current = Index::default();
        if available {
            for (slot, found) in [store.index(false), store.index(true)]
                .into_iter()
                .enumerate()
            {
                if let Some(index) = found? {
                    if index.generation % 2 != slot as u64 || index.generation == 0 {
                        return Err(STORAGE);
                    }
                    if index.generation > current.generation {
                        current = index;
                    }
                }
            }
            for row in &mut current.accounts {
                if row.temporary {
                    return Err(STORAGE);
                }
                if row.credential.load(&store)?.is_none() {
                    row.projects.clear();
                    row.servers.clear();
                    row.removing = true;
                }
                row.retain_granted_rules();
            }
            // A crash after add but before cleanup may leave both slots.
            if current.generation > 1 {
                current.clear_previous(&store)?;
            }
            current.retired.retain(|key| key.remove(&store).is_err());
        }
        Ok(Self {
            store,
            current,
            temporary: BTreeMap::new(),
            available,
            last_revision: 0,
        })
    }

    pub fn record_use(
        &mut self,
        id: &ConnectionIdV1,
        server: &super::server::Server,
        project: &Project,
        agent: &str,
    ) -> Result<()> {
        let g = self
            .current
            .accounts
            .iter_mut()
            .find(|a| &a.id == id)
            .and_then(|a| {
                a.servers
                    .iter_mut()
                    .find(|g| &g.server == server && &g.project == project)
            })
            .ok_or("unavailable")?;
        g.remember(agent);
        Ok(())
    }

    pub fn rows(&self) -> &[Account] {
        &self.current.accounts
    }

    pub fn find(&self, id: &ConnectionIdV1) -> Result<&Account> {
        self.rows().iter().find(|a| &a.id == id).ok_or(STORAGE)
    }

    fn loaded(&self, row: &Account) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if let Some(renewal) = &row.renewal {
            return Ok(Some(renewal.clone()));
        }
        if !row.temporary {
            return row.credential.load(&self.store);
        }
        self.temporary
            .get(&row.credential.id)
            .ok_or(STORAGE)?
            .read(&self.store, |bytes| Some(Zeroizing::new(bytes.to_vec())))
            .map_err(|_| STORAGE)
    }

    #[cfg(test)]
    pub fn for_call(
        &mut self,
        id: &ConnectionIdV1,
        service: Service,
        project: &Project,
        expected: Option<u64>,
        fresh: Option<oauth::Authorized>,
    ) -> Result<(u64, Zeroizing<Vec<u8>>)> {
        self.for_origin(id, service, project, None, expected, fresh)
    }

    pub fn for_origin(
        &mut self,
        id: &ConnectionIdV1,
        service: Service,
        project: &Project,
        server: Option<&super::server::Server>,
        expected: Option<u64>,
        fresh: Option<oauth::Authorized>,
    ) -> Result<(u64, Zeroizing<Vec<u8>>)> {
        // Even if access changed during the exchange, keep the new token for
        // revocation. Then check the original grant before returning it.
        let rotated = fresh.is_some();
        if let Some(fresh) = fresh {
            match self.renew(id, fresh) {
                Ok(()) => (),
                Err(STORAGE) if self.find(id)?.renewal_pending() => (),
                Err(error) => return Err(error),
            }
        }
        let row = self.find(id)?;
        let revision = row.revision;
        if expected.is_some_and(|previous| previous != revision)
            || !row.allows(service, project, server)
        {
            return Err("unavailable");
        }
        if !rotated && row.renewal_pending() {
            // A locked store need not interrupt reads from the in-memory grant.
            let _ = self.save_renewal(id);
        }
        Ok((revision, self.token(id)?))
    }

    pub fn optional_token(&self, id: &ConnectionIdV1) -> Result<Option<Zeroizing<Vec<u8>>>> {
        self.loaded(self.find(id)?)
    }

    pub fn token(&mut self, id: &ConnectionIdV1) -> Result<Zeroizing<Vec<u8>>> {
        if let Some(token) = self.loaded(self.find(id)?)? {
            return Ok(token);
        }
        self.begin_removal(id)?;
        Err("unavailable")
    }

    // The add is the commit. A second desktop cannot concurrently edit this
    // index (the owner holds the app-home lock for this session).
    fn commit(
        &mut self,
        mut accounts: Vec<Account>,
        saved: bool,
        retire: Option<Credential>,
    ) -> Result<()> {
        if saved {
            let generation = self.current.generation.checked_add(1).ok_or(STORAGE)?;
            let mut retired = self.current.retired.clone();
            retired.extend(retire);
            let mut lineage = self.current.lineage;
            if generation == 1 {
                getrandom::fill(&mut lineage).map_err(|_| STORAGE)?;
            }
            let mut index = Index {
                lineage,
                generation,
                accounts: accounts.iter().filter(|a| !a.temporary).cloned().collect(),
                retired,
            };
            let slot = generation % 2 == 1;
            // Retry a failed cleanup before reusing the slot. The add is
            // final even if clearing the previous slot fails afterwards.
            self.current.clear_previous(&self.store)?;
            self.store.add_index(slot, &index)?;
            self.current.lineage = lineage;
            self.current.generation = generation;
            if generation > 1 {
                let _ = self.current.clear_previous(&self.store);
            }
            index.retired.retain(|key| key.remove(&self.store).is_err());
            self.current.retired = index.retired;
            // Every durable commit includes all restrictions. Only the
            // successful add can make the remaining grants active again.
            for row in accounts.iter_mut().filter(|row| row.unsaved) {
                row.unsaved = false;
                row.revision = self.last_revision + 1;
            }
        }
        self.current.accounts = accounts;
        self.last_revision += 1;
        Ok(())
    }

    pub fn check_new(&self, service: Service, address: &str) -> Result<()> {
        let limit = match service {
            Service::Mail => MAX_MAIL_ACCOUNTS,
            Service::Issues => MAX_ISSUE_ACCOUNTS,
            Service::Custom => MAX_CUSTOM_ACCOUNTS,
        };
        let mut same = self.rows().iter().filter(|a| a.service == service);
        if same.clone().count() >= limit
            || same.any(|a| match service {
                // The host is canonical already. Paths and queries are case sensitive.
                Service::Custom => a.address == address,
                _ => a.address.eq_ignore_ascii_case(address),
            })
        {
            return Err("duplicate");
        }
        Ok(())
    }

    pub fn connect(
        &mut self,
        service: Service,
        previous: Option<&ConnectionIdV1>,
        name: Option<String>,
        auth: oauth::Authorized,
    ) -> Result<()> {
        let old = previous.map(|id| self.find(id).cloned()).transpose()?;
        if let Some(row) = &old {
            if row.removing || row.unsaved || row.service != service {
                return Err(STORAGE);
            }
            if service == Service::Custom && row.address != auth.email {
                return Err("wrong_account");
            }
            if service.is_mail() {
                if row.address != auth.email {
                    return Err("wrong_account");
                }
                let mut replacement = row.clone();
                replacement.revision = self.last_revision + 1;
                return self.save(replacement, old, auth.token);
            }
            // A new browser grant cannot prove the same user and workspace.
            // Replace an expired connection, including its ID and grants.
            if !row.needs_sign_in {
                return Err("duplicate");
            }
        } else {
            self.check_new(service, &auth.email)?;
        }
        let row = Account {
            revision: self.last_revision + 1,
            service,
            id: random_id()?,
            credential: Credential::new(random_id()?, &auth.token),
            name: name.unwrap_or_else(|| auth.email.clone()),
            address: auth.email,
            projects: BTreeSet::new(),
            servers: Vec::new(),
            rules: Vec::new(),
            needs_sign_in: false,
            temporary: false,
            removing: false,
            revoked: false,
            unsaved: false,
            renewal: None,
        };
        self.save(row, old, auth.token)
    }

    // Keep the freshest token for both reads and revocation. Retry persistence
    // without repeating the exchange or changing the connection's grants.
    pub fn renew(&mut self, id: &ConnectionIdV1, auth: oauth::Authorized) -> Result<()> {
        let row = self
            .current
            .accounts
            .iter_mut()
            .find(|a| &a.id == id)
            .ok_or(STORAGE)?;
        if row.service.is_mail() || row.address != auth.email {
            return Err("wrong_account");
        }
        row.renewal = Some(auth.token);
        self.last_revision += 1;
        self.save_renewal(id)
    }

    pub fn save_renewal(&mut self, id: &ConnectionIdV1) -> Result<()> {
        let mut row = self.find(id)?.clone();
        if row.unsaved || (row.needs_sign_in && !row.removing) {
            return Ok(());
        }
        if let Some(token) = row.renewal.take() {
            self.save(row, Some(self.find(id)?.clone()), token)?;
        }
        Ok(())
    }

    fn save(
        &mut self,
        mut row: Account,
        old: Option<Account>,
        token: Zeroizing<Vec<u8>>,
    ) -> Result<()> {
        if old.as_ref().is_some_and(|previous| previous.id == row.id) {
            row.credential = Credential::new(random_id()?, &token);
        }
        let credential = row.credential.clone();
        let key = credential.id.clone();
        if row.label().len() > 512
            || row.label().chars().any(char::is_control)
            || row.name.trim().is_empty()
        {
            return Err("invalid_client");
        }
        let sign_in = if self.available {
            // Publish the cleanup obligation before creating the item.
            // If the process stops now the next open discards any orphan.
            self.commit(self.rows().to_vec(), true, Some(credential.clone()))?;
            SignIn::connect(&self.store, key.clone(), token).map_err(|_| STORAGE)?
        } else {
            SignIn::until_quit(key.clone(), token).map_err(|_| STORAGE)?
        };
        row.temporary = sign_in.retention() == Retention::UntilQuit;
        row.needs_sign_in = false;
        if row.temporary && old.as_ref().is_some_and(|a| !a.temporary) {
            return Err(STORAGE);
        }
        let saved = !row.temporary;
        let mut rows = self.rows().to_vec();
        rows.retain(|a| old.as_ref().is_none_or(|previous| a.id != previous.id));
        rows.push(row);
        let retire = old
            .as_ref()
            .filter(|a| !a.temporary)
            .map(|a| a.credential.clone());
        if let Err(error) = self.commit(rows, saved, retire) {
            if sign_in.disconnect(&self.store).is_err() {
                // Keep the pending cleanup in future commits as well.
                self.current.retired.push(credential);
            }
            return Err(error);
        }
        if !saved {
            self.temporary.insert(key, sign_in);
        }
        if let Some(a) = old {
            self.temporary.remove(&a.credential.id);
        }
        Ok(())
    }

    // Adding a rule leaves other proposals waiting under their original
    // revision. Two approvals of the same tool keep the first rule's ID.
    pub fn save_rule(&mut self, id: &ConnectionIdV1, rule: Rule) -> Result<()> {
        let mut rows = self.rows().to_vec();
        let row = rows.iter_mut().find(|a| &a.id == id).ok_or(STORAGE)?;
        if !row.permits(Service::Custom, &rule.project) {
            return Err("unavailable");
        }
        if let Some(current) = row.rule(&rule.project, &rule.tool) {
            return (current.digest == rule.digest)
                .then_some(())
                .ok_or("unavailable");
        }
        let saved = !row.temporary;
        row.rules.push(rule);
        self.commit(rows, saved, None)
    }

    // Automatic expiry must not interrupt a different tool on this
    // connection. On a storage failure disable the connection until the save succeeds.
    pub fn expire_rules(
        &mut self,
        id: &ConnectionIdV1,
        stale: impl Fn(&Rule) -> bool,
    ) -> Result<()> {
        let mut rows = self.rows().to_vec();
        let row = rows.iter_mut().find(|a| &a.id == id).ok_or(STORAGE)?;
        row.rules.retain(|r| !stale(r));
        let saved = !row.temporary;
        self.commit(rows, saved, None).inspect_err(|_| {
            let _ = self.restrict(id, |row| row.rules.retain(|r| !stale(r)));
        })
    }

    pub fn set_project(
        &mut self,
        id: &ConnectionIdV1,
        project: Project,
        allow: bool,
    ) -> Result<()> {
        let row = self.find(id)?;
        if row.removing {
            return Err(STORAGE);
        }
        if !allow {
            return self.restrict(id, |row| {
                row.projects.remove(&project);
            });
        }
        if row.unsaved || (!row.service.is_mail() && row.needs_sign_in) {
            return Err(STORAGE);
        }
        self.edit(id, |row| {
            row.projects.insert(project);
        })
    }

    pub fn remove_rule(&mut self, id: &ConnectionIdV1, rule_id: &str) -> Result<()> {
        let index = self
            .find(id)?
            .rules
            .iter()
            .position(|r| r.id == rule_id)
            .ok_or("unavailable")?;
        self.restrict(id, |row| {
            row.rules.remove(index);
        })?;
        // As with switching off a project, a failed save leaves the account
        // disabled with Retry available in Settings.
        let _ = self.save_restrictions();
        Ok(())
    }

    pub fn edit(&mut self, id: &ConnectionIdV1, edit: impl FnOnce(&mut Account)) -> Result<()> {
        let mut rows = self.rows().to_vec();
        let row = rows.iter_mut().find(|a| &a.id == id).ok_or(STORAGE)?;
        let saved = !row.temporary;
        edit(row);
        row.retain_granted_rules();
        row.revision = self.last_revision + 1;
        self.commit(rows, saved, None)
    }

    // Revocations apply immediately, including when the index cannot be
    // written. The caller publishes this revision before retrying storage.
    pub fn restrict(
        &mut self,
        id: &ConnectionIdV1,
        change: impl FnOnce(&mut Account),
    ) -> Result<()> {
        let row = self
            .current
            .accounts
            .iter_mut()
            .find(|row| &row.id == id)
            .ok_or(STORAGE)?;
        change(row);
        row.retain_granted_rules();
        row.unsaved = !row.temporary;
        self.last_revision += 1;
        row.revision = self.last_revision;
        Ok(())
    }

    pub fn pending_restrictions(&self) -> bool {
        self.rows().iter().any(|row| row.unsaved)
    }

    pub fn save_restrictions(&mut self) -> Result<()> {
        if self.pending_restrictions() {
            self.commit(self.rows().to_vec(), true, None)?;
        }
        Ok(())
    }

    pub fn begin_removal(&mut self, id: &ConnectionIdV1) -> Result<()> {
        self.restrict(id, |row| {
            row.projects.clear();
            row.servers.clear();
            row.removing = true;
        })
    }

    pub fn persist_restriction(&mut self, id: &ConnectionIdV1) -> Result<Service> {
        let service = self.find(id)?.service;
        self.save_restrictions()?;
        Ok(service)
    }

    pub fn revocation(&self, id: &ConnectionIdV1) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let row = self.find(id)?;
        if !row.removing || row.unsaved {
            return Err(STORAGE);
        }
        if row.revoked {
            return Ok(None);
        }
        self.loaded(row)
    }

    // Only called after the provider has confirmed revocation or there
    // is no credential left to revoke. No network call holds the lock.
    pub fn finish_removal(&mut self, id: &ConnectionIdV1) -> Result<()> {
        let row = self.find(id)?.clone();
        if !row.removing || row.unsaved {
            return Err(STORAGE);
        }
        if !row.revoked {
            self.edit(id, |a| a.revoked = true)?;
        }
        if row.temporary {
            self.temporary.remove(&row.credential.id);
        } else {
            row.credential.remove(&self.store)?;
        }
        let mut rows = self.rows().to_vec();
        rows.retain(|a| &a.id != id);
        self.commit(rows, !row.temporary, None)
    }
}

#[cfg(test)]
pub(super) mod tests;
