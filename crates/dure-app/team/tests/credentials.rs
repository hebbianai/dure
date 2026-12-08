//! Credentials, the membership log and signatures: the contract's worked
//! example, and a log that two owners write.

mod support;

use dure_team::conversation::Visibility;
use dure_team::id::{ClientId, DeviceId, Handle, OrgId, PrincipalId, ResourceId, RoleName};
use dure_team::identity::{
    Change, Content, Departed, Entry, EntryHash, HostFingerprint, InvalidEntry, JoinCode,
    JoinerKeys, LogEntry, LogHead, Member, Membership, MembershipLog, MessageName, Place,
    PublicKey, Random, Signature, Signed, Statement, Version, Written,
};
use sha2::{Digest, Sha256};
use support::keys::TestKeys;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn organization() -> OrgId {
    OrgId::new("org-harbor").expect("valid")
}

fn principal(id: &str) -> PrincipalId {
    PrincipalId::new(id).expect("valid")
}

fn key(text: &str) -> PublicKey {
    PublicKey::parse(text).expect("a key")
}

fn member(name: &str, person_key: PublicKey, role: &str) -> Member {
    Member {
        principal: principal(&format!("prn-{name}")),
        person_key,
        role: RoleName::new(role).expect("valid"),
        handle: Handle::new(name).expect("valid"),
        display_name: format!("{}{}", name[..1].to_uppercase(), &name[1..]),
    }
}

/// Section 13 of the contract, whose author computed it without this code.
#[test]
fn the_bytes_are_those_of_the_contract_s_worked_example() {
    let root_key = key("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
    let joiner = JoinerKeys {
        invite_key: key("ec172b93ad5e563bf4932c70e1245034c35467ef2efd4d64ebf819683467e2bf"),
        person_key: key("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"),
        device_key: key("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"),
        random: Random::new([0x11; 32]),
    };
    assert_eq!(
        joiner.commitment().to_string(),
        "070983c862dcdb070e59c05611b5b636b5cc5db2a931732f6e57fe7fce91e2f4"
    );
    let host = HostFingerprint::new(Sha256::digest("example host certificate").into());
    let owner_random = Random::new([0x22; 32]);
    let code = JoinCode::of(&host, &organization(), &root_key, &joiner, &owner_random);
    assert_eq!(code.to_string(), "195113");

    let entry: LogEntry = Signed {
        statement: Entry {
            seq: 1,
            prev: LogHead::START.hash,
            change: Change::Member {
                by: principal("prn-mina"),
                member: member("mina", root_key, "organization.owner"),
            },
        },
        signature: Signature::parse(
            "0705d4fe3160173e980bd2d939c505e044730634ae7ffa802ce5616319bdab7a\
             f73cddcbc8749f118ba59ae84d313a85468d0aac8024a115a6513f0e06a0070c",
        )
        .expect("a signature"),
    };
    let input = entry.statement.signing_input(&organization());
    let input = input.expect("a certificate has a form");
    assert_eq!(input.as_bytes().len(), 182);
    assert_eq!(
        hex(&Sha256::digest(input.as_bytes())),
        "8ef989d7ceede1008852995f6b3c7dc86f5c872b658d709beff19254f8d7c232"
    );
    let hash = entry.hash(&organization()).expect("and a hash");
    assert_eq!(
        hash.to_string(),
        "6b5e3787535cd4c050fd8c8334b686d53131301cd304a44e3ee68a3830308300"
    );

    let name = |person: &str, device: &str, client_id: &str| MessageName {
        principal: principal(person),
        device: DeviceId::new(device).expect("valid"),
        client_id: ClientId::new(client_id).expect("valid"),
    };
    let posted = name("prn-theo", "mdev-theo1", "c-0001");
    let root = name("prn-mina", "mdev-mina1", "c-0042");
    let conversation = |id: &str| ResourceId::new(id).expect("valid");
    let (general, direct) = (conversation("cnv-general"), conversation("cnv-dm-7"));
    let channel = Place::Channel {
        conversation: &general,
        visibility: Visibility::Open,
    };
    let dm = Place::Dm {
        conversation: &direct,
        parties: &[principal("prn-theo"), principal("prn-mina")],
    };
    let cases: [(Place<'_>, Option<&MessageName>, &[&str], &str); 4] = [
        (
            channel,
            None,
            &["prn-mina", "prn-ada"],
            "aa248f316a0684824ff6f3c3911875138e3b4cb65bc8c81cba0beb77e8edde73",
        ),
        (
            channel,
            Some(&root),
            &[],
            "7a3f674dcd0e4f26b98837cf08b88bd813f0fde3450e7aeadc2b85c4320f6563",
        ),
        (
            channel,
            None,
            &["prn-b", "prn-ab", "prn-b"],
            "7915e029e570edf5450e65053b98a309dd3033af0d9237501660a348a49ee2bd",
        ),
        (
            dm,
            None,
            &[],
            "6ea8c78b0fda45a6b41d22824a3f2fdb2b322f2e98a95c23f6736faea9a1d0e1",
        ),
    ];
    for (place, thread_root, mentions, expected) in cases {
        let mentions: Vec<PrincipalId> = mentions.iter().copied().map(principal).collect();
        let written = Written {
            name: &posted,
            place,
            head: LogHead { seq: 1, hash },
            thread_root,
            content: Some(Content {
                sent_at_ms: 1_796_700_000_000,
                body: "Shipping at 3.\nOK?",
                mentions: &mentions,
            }),
        };
        let version = Version::posted(posted.device.clone());
        let input = written.signing_input(&organization(), &version);
        let input = input.expect("a message as it was posted");
        assert_eq!(hex(&Sha256::digest(input.as_bytes())), expected);
    }
}

/// A log that the test signs, with any key it likes.
struct Harbor {
    keys: TestKeys,
    log: MembershipLog,
}

impl Harbor {
    /// Mina created it.
    fn new() -> Self {
        let mut keys = TestKeys::default();
        for name in ["mina", "ada", "theo", "zoe"] {
            keys.make(name);
        }
        let mut harbor = Self {
            keys,
            log: MembershipLog::default(),
        };
        harbor
            .add(admits("mina", "mina", "organization.owner"), "mina")
            .expect("the creator's own certificate");
        harbor
    }

    fn add(&mut self, change: Change, signer: &str) -> Result<(), InvalidEntry> {
        let head = self.log.head();
        self.add_at(head.seq + 1, head.hash, change, signer)
    }

    fn add_at(
        &mut self,
        seq: u64,
        prev: EntryHash,
        change: Change,
        signer: &str,
    ) -> Result<(), InvalidEntry> {
        let entry = Entry { seq, prev, change };
        let signer = TestKeys::public(signer);
        let entry = Signed::sign(entry, &organization(), &self.keys, &signer)
            .expect("the key is held and the change has a form");
        let root_key = TestKeys::public("mina");
        self.log
            .extend(&organization(), &root_key, &self.keys, [&entry])
    }

    fn is_in(&self, name: &str) -> bool {
        self.log
            .person(&principal(&format!("prn-{name}")))
            .is_some_and(|person| person.is_in())
    }
}

fn admits(by: &str, name: &str, role: &str) -> Change {
    Change::Member {
        by: principal(&format!("prn-{by}")),
        member: member(name, TestKeys::public(name), role),
    }
}

fn departed(name: &str) -> Departed {
    Departed {
        principal: principal(&format!("prn-{name}")),
        person_key: TestKeys::public(name),
        at_ms: 5,
    }
}

fn removes(by: &str, name: &str) -> Change {
    Change::Removal {
        by: principal(&format!("prn-{by}")),
        departed: departed(name),
    }
}

fn leaves(name: &str) -> Change {
    Change::Leave {
        departed: departed(name),
    }
}

#[test]
fn two_owners_write_one_log_and_each_rule_refuses_its_entry() {
    let mut harbor = Harbor::new();
    let start = harbor.log.head();
    assert_eq!(
        harbor.add(leaves("mina"), "mina"),
        Err(InvalidEntry::LastOwner)
    );
    assert_eq!(
        harbor.add(admits("mina", "ada", "organization.owner"), "mina"),
        Ok(())
    );
    assert_eq!(
        harbor.add(admits("ada", "theo", "organization.member"), "ada"),
        Ok(())
    );

    let refused = [
        (removes("mina", "mina"), "mina", InvalidEntry::Themselves),
        (removes("mina", "zoe"), "mina", InvalidEntry::NotIn),
        (removes("mina", "theo"), "ada", InvalidEntry::Signature),
        (removes("theo", "ada"), "theo", InvalidEntry::NotAnOwner),
        (leaves("theo"), "mina", InvalidEntry::Signature),
        (
            admits("ada", "theo", "organization.member"),
            "ada",
            InvalidEntry::AlreadyIn,
        ),
    ];
    for (change, signer, reason) in refused {
        assert_eq!(
            harbor.add(change.clone(), signer),
            Err(reason),
            "{change:?}"
        );
    }
    let zoe = admits("mina", "zoe", "organization.member");
    assert_eq!(
        harbor.add_at(3, start.hash, zoe.clone(), "mina"),
        Err(InvalidEntry::OutOfOrder { newest: 3 })
    );
    assert_eq!(
        harbor.add_at(4, start.hash, zoe, "mina"),
        Err(InvalidEntry::OtherHistory)
    );
    assert_eq!(harbor.log.head().seq, 3, "what was refused left nothing");

    // Once Ada is out, she lets nobody in, and Mina cannot leave.
    assert_eq!(harbor.add(removes("mina", "ada"), "mina"), Ok(()));
    let late = admits("ada", "zoe", "organization.member");
    assert_eq!(harbor.add(late, "ada"), Err(InvalidEntry::NotAnOwner));
    assert_eq!(
        harbor.add(leaves("mina"), "mina"),
        Err(InvalidEntry::LastOwner)
    );
    assert_eq!(harbor.add(leaves("theo"), "theo"), Ok(()));
    assert!(harbor.is_in("mina") && !harbor.is_in("ada") && !harbor.is_in("theo"));
    // Whoever went does not come back under the same id and key.
    let again = admits("mina", "theo", "organization.member");
    assert_eq!(harbor.add(again, "mina"), Err(InvalidEntry::AlreadyIn));
}

#[test]
fn an_entry_is_one_document_and_a_change_no_build_knows_still_reads() {
    let harbor = Harbor::new();
    let entry = Entry {
        seq: 2,
        prev: harbor.log.head().hash,
        change: removes("mina", "theo"),
    };
    let entry = Signed::sign(
        entry,
        &organization(),
        &harbor.keys,
        &TestKeys::public("mina"),
    )
    .expect("the key is held");
    let written = serde_json::to_value(&entry).expect("encodes");
    assert_eq!(
        written,
        serde_json::json!({
            "entry": "removal",
            "seq": 2,
            "prev": harbor.log.head().hash.to_string(),
            "by": "prn-mina",
            "principal": "prn-theo",
            "personKey": TestKeys::public("theo").to_string(),
            "atMs": 5,
            "signature": entry.signature.to_string(),
        })
    );
    assert_eq!(
        serde_json::from_value::<LogEntry>(written.clone()).expect("reads"),
        entry
    );
    let mut newer = written;
    newer["entry"] = "promotion".into();
    let unknown: LogEntry = serde_json::from_value(newer).expect("reads");
    assert_eq!(unknown.statement.change, Change::Unknown);
    assert_eq!(unknown.hash(&organization()), None);
    let mut log = harbor.log.clone();
    let extended = log.extend(
        &organization(),
        &TestKeys::public("mina"),
        &harbor.keys,
        [&unknown],
    );
    assert_eq!(extended, Err(InvalidEntry::UnknownChange));
    assert_eq!(log, harbor.log, "the log ends before it");
}
