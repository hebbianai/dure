//! Proving who we are to a server whose host key was already accepted.
//!
//! No connection asks for the agent to be forwarded: it signs here, and the
//! server never gets to use it.

use crate::error::SshTransportError;
use crate::session::{AuthenticatedSession, SshAuthentication};
use russh::client::AuthResult;
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::ssh_key::public::KeyData;
use russh::keys::{
    Algorithm, Error as KeyError, HashAlg, PrivateKey, PrivateKeyWithHashAlg, decode_secret_key,
};
use russh::{AgentAuthError, Signer};
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What is left of the deadline to say that the agent did not answer.
const AGENT_REPORT: Duration = Duration::from_millis(250);

/// How a login that was not refused went.
pub(crate) enum SignedIn {
    Yes,
    /// The server hung up while it was offered the agent's keys, as servers do
    /// after a few: a new connection may still take the key files. Says so.
    HungUpOnAgent(String),
}

/// Signs in to `target` as `user`, by `deadline`.
pub(crate) async fn sign_in(
    session: &mut AuthenticatedSession,
    authentication: &SshAuthentication,
    user: &str,
    target: &str,
    deadline: Instant,
) -> Result<SignedIn, SshTransportError> {
    let lost = |error: russh::Error| SshTransportError::Connect {
        target: target.to_string(),
        detail: error.to_string(),
    };
    let signed_in = match authentication {
        SshAuthentication::Password(password) => session
            .authenticate_password(user, password.clone())
            .await
            .map_err(lost)?
            .success(),
        SshAuthentication::PrivateKey {
            openssh_pem,
            passphrase,
        } => {
            let key = private_key(openssh_pem, passphrase.as_deref())?;
            let mut offers = Offers::new(session, user);
            offers.key(key).await.map_err(lost)?.success()
        }
        SshAuthentication::Automatic { agent, keys } => {
            let nothing = session.authenticate_none(user).await.map_err(lost)?;
            if nothing.success() {
                return Ok(SignedIn::Yes);
            }
            let mut offers = Offers::new(session, user);
            if *agent {
                // Allow a key file time for a round trip after a silent
                // agent, leaving at least half the wait for the person.
                let reserve = if keys.is_empty() {
                    AGENT_REPORT
                } else {
                    Duration::from_millis(1_500)
                        .min(deadline.saturating_duration_since(Instant::now()) / 2)
                };
                let until = deadline.checked_sub(reserve).unwrap_or(deadline);
                if offers.agent_keys(until).await {
                    return Ok(SignedIn::Yes);
                }
                if offers.hung_up {
                    let why = offers.agent.get_or_insert_with(|| {
                        "the server hung up before it was offered every key".to_string()
                    });
                    if !keys.is_empty() {
                        return Ok(SignedIn::HungUpOnAgent(why.clone()));
                    }
                }
            }
            if !offers.key_files(keys).await.map_err(lost)? {
                return Err(offers.failure());
            }
            true
        }
    };
    if signed_in {
        Ok(SignedIn::Yes)
    } else {
        Err(refused(user, None))
    }
}

/// The keys one connection has been offered.
struct Offers<'a> {
    session: &'a mut AuthenticatedSession,
    user: &'a str,
    /// The signature the server takes from RSA keys, once it was asked.
    rsa_hash: Option<Option<HashAlg>>,
    refused_keys: Vec<KeyData>,
    refused: bool,
    /// The server takes no further key.
    hung_up: bool,
    /// A key the server would take was not signed with.
    unsigned: bool,
    /// Why the first unusable key file is.
    unusable: Option<SshTransportError>,
    /// Why the agent did not offer, or sign with, all it holds.
    agent: Option<String>,
}

impl<'a> Offers<'a> {
    fn new(session: &'a mut AuthenticatedSession, user: &'a str) -> Self {
        Self {
            session,
            user,
            rsa_hash: None,
            refused_keys: Vec::new(),
            refused: false,
            hung_up: false,
            unsigned: false,
            unusable: None,
            agent: None,
        }
    }

    async fn key(&mut self, key: PrivateKey) -> Result<AuthResult, russh::Error> {
        let hash = self.signature_hash(&key.algorithm()).await;
        self.session
            .authenticate_publickey(self.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
            .await
    }

    /// RSA is three signature algorithms wearing one key format, and a server
    /// that has disabled the SHA-1 one refuses an otherwise valid key, so ask
    /// which it will take. Only for RSA, and once: the question waits up to a
    /// second for the server's extension info, and paying that on every attach
    /// with an Ed25519 key would put a second of latency on the common path
    /// for nothing.
    async fn signature_hash(&mut self, algorithm: &Algorithm) -> Option<HashAlg> {
        if !matches!(algorithm, Algorithm::Rsa { .. }) {
            return None;
        }
        if self.rsa_hash.is_none() {
            let best = self.session.best_supported_rsa_hash().await;
            self.rsa_hash = Some(best.ok().flatten().flatten());
        }
        self.rsa_hash.flatten()
    }

    /// Notes the server's answer, and says whether it let us in.
    fn answered(&mut self, answer: &AuthResult) -> bool {
        if let AuthResult::Failure {
            remaining_methods, ..
        } = answer
        {
            self.refused = true;
            // Also what a connection that ended reads as.
            self.hung_up = remaining_methods.is_empty();
        }
        answer.success()
    }

    /// Offers each key file the agent did not hold, and says whether one
    /// signed us in.
    async fn key_files(&mut self, pems: &[String]) -> Result<bool, russh::Error> {
        for pem in pems {
            if self.hung_up {
                break;
            }
            let key = match private_key(pem, None) {
                Ok(key) => key,
                Err(error) => {
                    self.unusable.get_or_insert(error);
                    continue;
                }
            };
            let public = key.public_key().key_data().clone();
            if self.refused_keys.contains(&public) {
                continue;
            }
            let answer = self.key(key).await?;
            if self.answered(&answer) {
                return Ok(true);
            }
            self.refused_keys.push(public);
        }
        Ok(false)
    }

    /// Offers each key of the person's SSH agent, and says whether one signed
    /// us in. The agent has until `until` to answer.
    async fn agent_keys(&mut self, until: Instant) -> bool {
        let (agent, identities) = match in_time(until, listed_agent()).await {
            Ok(listed) => listed,
            Err(error) => {
                self.agent = Some(error.to_string());
                return false;
            }
        };
        let mut signer = PatientAgent { agent, until };
        for identity in identities {
            let hash = self
                .signature_hash(&identity.public_key().algorithm())
                .await;
            let answer = match identity {
                AgentIdentity::PublicKey { key, .. } => {
                    let public = key.key_data().clone();
                    let answer = self
                        .session
                        .authenticate_publickey_with(self.user, key, hash, &mut signer)
                        .await;
                    if matches!(answer, Ok(AuthResult::Failure { .. })) {
                        self.refused_keys.push(public);
                    }
                    answer
                }
                // Its plain key may still be taken.
                AgentIdentity::Certificate { certificate, .. } => {
                    self.session
                        .authenticate_certificate_with(self.user, certificate, hash, &mut signer)
                        .await
                }
            };
            match answer {
                Ok(answer) => {
                    if self.answered(&answer) {
                        return true;
                    }
                }
                Err(AgentAuthError::Send(_)) => self.hung_up = true,
                Err(AgentAuthError::Key(error)) => {
                    self.unsigned = true;
                    self.agent.get_or_insert(error.to_string());
                }
            }
            // An agent that ran out of time still owes an answer, and would
            // give it to the next question.
            if self.hung_up || Instant::now() >= until {
                break;
            }
        }
        false
    }

    /// What the person can act on: a key the server would have taken, then the
    /// server's refusal, then why it was offered none.
    fn failure(self) -> SshTransportError {
        match (self.agent, self.unusable) {
            (Some(detail), _) if self.unsigned => SshTransportError::Agent { detail },
            (_, Some(unusable)) if !self.refused => unusable,
            (Some(detail), None) if !self.refused => SshTransportError::Agent { detail },
            (agent, _) => refused(self.user, agent),
        }
    }
}

fn refused(user: &str, agent: Option<String>) -> SshTransportError {
    SshTransportError::Authentication {
        user: user.to_string(),
        agent,
    }
}

fn private_key(
    openssh_pem: &str,
    passphrase: Option<&str>,
) -> Result<PrivateKey, SshTransportError> {
    decode_secret_key(openssh_pem, passphrase).map_err(|error| SshTransportError::PrivateKey {
        detail: error.to_string(),
    })
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// The agent, which signs by `until` or not at all.
struct PatientAgent {
    agent: Agent,
    until: Instant,
}

impl Signer for PatientAgent {
    type Error = AgentAuthError;

    async fn auth_sign(
        &mut self,
        key: &AgentIdentity,
        hash_alg: Option<HashAlg>,
        to_sign: Vec<u8>,
    ) -> Result<Vec<u8>, Self::Error> {
        let signed = self.agent.sign_request(key, hash_alg, to_sign);
        Ok(in_time(self.until, signed).await?)
    }
}

async fn in_time<T>(
    until: Instant,
    answer: impl Future<Output = Result<T, KeyError>>,
) -> Result<T, KeyError> {
    tokio::time::timeout_at(until.into(), answer)
        .await
        .unwrap_or_else(|_| {
            Err(KeyError::IO(io::Error::new(
                io::ErrorKind::TimedOut,
                "it did not answer in time, and may be waiting for you to allow the key",
            )))
        })
}

async fn listed(mut agent: Agent) -> Result<(Agent, Vec<AgentIdentity>), KeyError> {
    let identities = agent.request_identities().await?;
    Ok((agent, identities))
}

/// The agent `SSH_AUTH_SOCK` names, and its keys.
#[cfg(unix)]
async fn listed_agent() -> Result<(Agent, Vec<AgentIdentity>), KeyError> {
    listed(AgentClient::connect_env().await?.dynamic()).await
}

/// Pageant where it runs, otherwise the OpenSSH agent service, and its keys.
#[cfg(windows)]
async fn listed_agent() -> Result<(Agent, Vec<AgentIdentity>), KeyError> {
    const OPENSSH_AGENT: &str = r"\\.\pipe\openssh-ssh-agent";
    // Pageant's absence may show only when it is asked for its keys.
    if let Ok(pageant) = AgentClient::connect_pageant().await
        && let Ok(listed) = listed(pageant.dynamic()).await
    {
        return Ok(listed);
    }
    listed(
        AgentClient::connect_named_pipe(OPENSSH_AGENT)
            .await?
            .dynamic(),
    )
    .await
}
