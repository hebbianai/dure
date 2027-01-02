//! Work invitations on the real host, using the same commands an older
//! member app sends. Each attempt runs through the store's own queue.

use dure_team::host::{HostFrame, JoinerFrame, Reply};
use dure_team::id::RoleName;
use dure_team::identity::{Commitment, Invitation, Signed};

use super::*;

fn questions() -> FoundingName {
    FoundingName::Questions {
        name: "Harbor".into(),
    }
}

#[tokio::test]
async fn a_legacy_founding_cannot_answer_a_request_for_a_private_workspace() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path(), fixed(NOW)).await;
    let request = client();
    host.create(request.clone(), founding())
        .await
        .unwrap()
        .unwrap();
    let mut private = founding();
    private.name = questions();
    assert_eq!(
        host.create(request, private).await.unwrap(),
        Err(Refusal::ClientIdReused)
    );
    host.close().await;
}

#[tokio::test]
async fn only_one_channel_one_invitation_and_one_join_can_win() {
    let home = tempfile::tempdir().unwrap();
    let first = host(home.path(), fixed(NOW)).await;
    let mut keys = Seeds::default();
    let mut founder = signing_founding(&mut keys);
    founder.name = questions();
    let made = first
        .create(client(), founder.clone())
        .await
        .unwrap()
        .unwrap();
    let org = &made.organization;
    let seal = sealing(&made, &founder, &keys, true);
    first.seal(org, seal).await.unwrap().unwrap();
    first.close().await;
    drop(first);

    // The restriction survives reopening, even with ordinary channel and
    // invitation frames. No guest has to understand a new capability.
    let host = host(home.path(), fixed(NOW)).await;
    assert!(host.list().await.unwrap()[0].agent_questions);
    let invite_keys = [keys.make(25), keys.make(26)];
    let owner = |cmd| signed_command(&made, cmd, &keys, &founder.root.device_key, true);
    let create = |name: &str| {
        host.run_signed(
            org,
            owner(Command::CreateChannel {
                name: name.to_string(),
                client_id: client(),
                visibility: Visibility::Private,
            }),
        )
    };
    let (a, b) = tokio::join!(create("one"), create("two"));
    let channel = match (a.unwrap(), b.unwrap()) {
        (Ok(Reply::Conversation { id }), Err(_)) | (Err(_), Ok(Reply::Conversation { id })) => id,
        other => panic!("expected one channel: {other:?}"),
    };
    let offer = |key| {
        let statement = Signed::sign(
            Invitation {
                by: made.principal.clone(),
                key,
                role: RoleName::new("organization.member").unwrap(),
                conversations: vec![channel.clone()],
                expires_at_ms: NOW as u64 + 60_000,
            },
            org,
            &keys,
            &founder.root.person_key,
        )
        .unwrap();
        host.run_signed(org, owner(Command::Invite { statement }))
    };
    let (a, b) = tokio::join!(offer(invite_keys[0]), offer(invite_keys[1]));
    let link = match (a.unwrap(), b.unwrap()) {
        (Ok(Reply::Invited { invite }), Err(_)) | (Err(_), Ok(Reply::Invited { invite })) => invite,
        other => panic!("expected one link: {other:?}"),
    };
    let attempt = |seed| {
        host.join(
            org,
            link.clone(),
            JoinerFrame::Commit {
                commitment: Commitment::new([seed; 32]),
            },
        )
    };
    let (a, b) = tokio::join!(attempt(1), attempt(2));
    assert!(matches!(
        (a.unwrap(), b.unwrap()),
        (Ok(HostFrame::Challenge(_)), Err(Refusal::InviteUsed))
            | (Err(Refusal::InviteUsed), Ok(HostFrame::Challenge(_)))
    ));
    host.close().await;
}
