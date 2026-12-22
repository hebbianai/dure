//! Proving who we are to a server whose host key was already accepted.
//!
//! No connection asks for the agent to be forwarded: it signs here, and the
//! server never gets to use it.

use crate::error::SshTransportError;
use crate::session::{AuthenticatedSession, SshAuthentication};
use russh::client::AuthResult;
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, decode_secret_key,
};
use std::sync::Arc;

/// Signs in to `target` as `user`.
pub(crate) async fn sign_in(
    session: &mut AuthenticatedSession,
    authentication: &SshAuthentication,
    user: &str,
    target: &str,
) -> Result<(), SshTransportError> {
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
            offer_key(session, user, key).await.map_err(lost)?.success()
        }
        SshAuthentication::Automatic { agent, keys } => {
            let nothing = session.authenticate_none(user).await.map_err(lost)?;
            if nothing.success() {
                return Ok(());
            }
            let mut tried = Tried::default();
            if *agent && offer_agent_keys(session, user, &mut tried).await {
                return Ok(());
            }
            for pem in keys {
                if tried.ended {
                    break;
                }
                let key = match private_key(pem, None) {
                    Ok(key) => key,
                    Err(error) => {
                        tried.unusable.get_or_insert(error);
                        continue;
                    }
                };
                if tried.refused.contains(key.public_key()) {
                    continue;
                }
                let public = key.public_key().clone();
                let answer = offer_key(session, user, key).await.map_err(lost)?;
                if tried.answered(public, &answer) {
                    return Ok(());
                }
            }
            return Err(tried.failure(user));
        }
    };
    if signed_in {
        Ok(())
    } else {
        Err(refused(user))
    }
}

/// What an automatic login has tried without success.
#[derive(Default)]
struct Tried {
    refused: Vec<PublicKey>,
    /// Why the first credential that could not be offered could not.
    unusable: Option<SshTransportError>,
    /// The server takes no further key: servers bound how many they are
    /// offered, and hang up after.
    ended: bool,
}

impl Tried {
    /// Notes the server's answer to `key`, and whether it let us in.
    fn answered(&mut self, key: PublicKey, answer: &AuthResult) -> bool {
        if let AuthResult::Failure {
            remaining_methods, ..
        } = answer
        {
            self.ended = remaining_methods.is_empty();
            self.refused.push(key);
        }
        answer.success()
    }

    /// The server's refusal where it was offered a key, otherwise why none
    /// could be offered.
    fn failure(self, user: &str) -> SshTransportError {
        self.unusable
            .filter(|_| self.refused.is_empty())
            .unwrap_or_else(|| refused(user))
    }
}

fn refused(user: &str) -> SshTransportError {
    SshTransportError::Authentication {
        user: user.to_string(),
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

async fn offer_key(
    session: &mut AuthenticatedSession,
    user: &str,
    key: PrivateKey,
) -> Result<AuthResult, russh::Error> {
    let hash = signature_hash(session, &key.algorithm()).await;
    session
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
        .await
}

/// RSA is three signature algorithms wearing one key format, and a server that
/// has disabled the SHA-1 one refuses an otherwise valid key, so ask which it
/// will take. Only for RSA: the question waits up to a second for the server's
/// extension info, and paying that on every attach with an Ed25519 key would
/// put a second of latency on the common path for nothing.
async fn signature_hash(session: &AuthenticatedSession, algorithm: &Algorithm) -> Option<HashAlg> {
    if !matches!(algorithm, Algorithm::Rsa { .. }) {
        return None;
    }
    session
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten()
}

/// Offers each key of the person's SSH agent, and says whether one signed us
/// in. A key the agent will not sign with is passed over.
async fn offer_agent_keys(
    session: &mut AuthenticatedSession,
    user: &str,
    tried: &mut Tried,
) -> bool {
    let unavailable = |detail: String| SshTransportError::Agent { detail };
    let listed = async {
        let mut agent = connect_agent().await?;
        let identities = agent.request_identities().await?;
        Ok::<_, russh::keys::Error>((agent, identities))
    };
    let (mut agent, identities) = match listed.await {
        Ok(listed) => listed,
        Err(error) => {
            tried.unusable = Some(unavailable(error.to_string()));
            return false;
        }
    };
    for identity in identities {
        if tried.ended {
            break;
        }
        let public = identity.public_key().into_owned();
        let hash = signature_hash(session, &public.algorithm()).await;
        let answer = match identity {
            AgentIdentity::PublicKey { key, .. } => {
                session
                    .authenticate_publickey_with(user, key, hash, &mut agent)
                    .await
            }
            AgentIdentity::Certificate { certificate, .. } => {
                session
                    .authenticate_certificate_with(user, certificate, hash, &mut agent)
                    .await
            }
        };
        match answer {
            Ok(answer) if tried.answered(public, &answer) => return true,
            Ok(_) => {}
            Err(error) => {
                tried.unusable.get_or_insert(unavailable(error.to_string()));
            }
        }
    }
    false
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// The agent `SSH_AUTH_SOCK` names.
#[cfg(unix)]
async fn connect_agent() -> Result<Agent, russh::keys::Error> {
    Ok(AgentClient::connect_env().await?.dynamic())
}

/// Pageant where it runs, otherwise the OpenSSH agent service.
#[cfg(windows)]
async fn connect_agent() -> Result<Agent, russh::keys::Error> {
    const OPENSSH_AGENT: &str = r"\\.\pipe\openssh-ssh-agent";
    if let Ok(pageant) = AgentClient::connect_pageant().await {
        return Ok(pageant.dynamic());
    }
    Ok(AgentClient::connect_named_pipe(OPENSSH_AGENT)
        .await?
        .dynamic())
}
