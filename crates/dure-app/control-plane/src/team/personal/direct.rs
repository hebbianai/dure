//! What an agent says to its person, and the person to it (#2651): their
//! direct conversation, opened with no setup and kept until it is read.
//!
//! This backend makes one of its agents known with no managers, and opens
//! its conversation with the person, the first time the agent speaks to
//! them (`dure notify`) or they write to it. Neither costs anyone's budget
//! (the core's rule for one's own agent), and both may be asked again. Each
//! time, the name the agent is known by now is kept with it, so that its
//! conversation still says whose it is once the agent is gone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use dure_team::home::HomeChange;
use dure_team::host::{Command, Reply, Served};
use dure_team::id::{AgentRef, ClientId, HomeId, PrincipalId, ResourceId};

use super::{Decided, Opened, PersonalError, UploadError, Who, refused_as_unavailable};

impl Opened {
    /// Makes `agent`, one of this backend's agents here now, known with no
    /// managers, and opens the person's direct conversation with it: the
    /// conversation and the agent's principal. Keeps `name` as the one it
    /// is known by.
    pub(crate) async fn open_with(
        &self,
        home: &HomeId,
        agent: AgentRef,
        name: String,
    ) -> Result<Decided<(ResourceId, PrincipalId)>, PersonalError> {
        let who = Who::Person {
            present: BTreeSet::from([agent.clone()]),
        };
        let register = Command::RegisterAgent {
            agent: agent.clone(),
            managers: Vec::new(),
        };
        let principal = match self.run(home, who.clone(), register).await? {
            Decided::Done(Reply::Agent { principal }) => principal,
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let open = Command::OpenDm {
            with: principal.clone(),
            via: None,
        };
        let named = vec![HomeChange::Named { agent, name }];
        Ok(match self.run_keeping(home, who, open, named).await? {
            Decided::Done(Reply::Conversation { id }) => Decided::Done((id, principal)),
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(refusal) => Decided::Refused(refusal),
            Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
        })
    }

    /// Keeps what `agent` says to the person, as a message of the agent's in
    /// their direct conversation, opened first if it must be: where it
    /// stands, the conversation and its number. Sent again under the same
    /// `client_id`, it is kept once. What looks like a secret is taken out
    /// before it is written, as of every agent's post. The files at `files`
    /// on this computer go with it, read here.
    pub(crate) async fn say(
        &self,
        home: &HomeId,
        agent: AgentRef,
        name: String,
        text: String,
        files: Vec<PathBuf>,
        client_id: ClientId,
    ) -> Result<Decided<(ResourceId, u64)>, PersonalError> {
        let conversation = match self.open_with(home, agent.clone(), name).await? {
            Decided::Done((conversation, _)) => conversation,
            Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let mut attachments = Vec::new();
        for (number, path) in files.into_iter().enumerate() {
            let file = ClientId::new(format!("{}-f{number}", client_id.as_str()))
                .map_err(|why| PersonalError::Unavailable(why.to_string()))?;
            let who = Who::Agent(agent.clone());
            let uploaded = self
                .upload_path(home, who, conversation.clone(), path, file)
                .await
                .map_err(|error| match error {
                    UploadError::Workspace(error) => error,
                    other => PersonalError::Unavailable(format!("a file was not read: {other:?}")),
                })?;
            match uploaded {
                Decided::Done(attachment) => attachments.push(attachment),
                Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
                Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
            }
        }
        let post = Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: text,
            mentions: Vec::new(),
            attachments,
            client_id,
            signed: None,
        };
        Ok(match self.run(home, Who::Agent(agent), post).await? {
            Decided::Done(Reply::Posted { seq, .. }) => Decided::Done((conversation, seq)),
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(refusal) => Decided::Refused(refusal),
            Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
        })
    }

    /// The names this backend last knew `agents` by, of those it kept one
    /// for: what a list shows for an agent that is gone.
    pub(crate) async fn last_names(
        &self,
        agents: Vec<AgentRef>,
    ) -> Result<BTreeMap<AgentRef, String>, PersonalError> {
        let read = self.store.serve_home(move |_, records, _| {
            let names = agents
                .into_iter()
                .filter_map(|agent| records.name(&agent).map(|name| (agent, name)))
                .collect();
            (
                Served {
                    answer: Ok(names),
                    changes: Vec::new(),
                    effects: Vec::new(),
                },
                Vec::new(),
            )
        });
        refused_as_unavailable(read.await.map_err(PersonalError::Store)?)
    }
}

fn unexpected(reply: &Reply) -> PersonalError {
    PersonalError::Unavailable(format!("the workspace answered {reply:?}"))
}
