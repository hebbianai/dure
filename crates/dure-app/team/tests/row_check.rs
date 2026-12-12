//! What a relation row must satisfy before it is written.

mod support;

use dure_team::id::{PrincipalId, RelationId, RoleName};
use dure_team::policy::{
    Condition, MAX_SET_ROWS, PolicySnapshot, RelationRow, RowError, SetRef, Subject, check_row,
};

const HARBOR: &str = "org-harbor/organization/org-harbor";
const DESIGN: &str = "org-harbor/conversation/design";
const NOTES: &str = "org-mina/conversation/notes";

fn row(id: &str, subject: Subject, role: &str, on: &str) -> RelationRow {
    RelationRow {
        id: RelationId::new(id).expect("valid"),
        subject,
        role: RoleName::new(role).expect("valid"),
        object: support::resource(on),
        condition: Condition::default(),
    }
}

fn principal(id: &str) -> Subject {
    Subject::Principal {
        id: PrincipalId::new(id).expect("valid"),
    }
}

fn set(object: &str, role: &str) -> Subject {
    Subject::Set(SetRef {
        object: support::resource(object),
        role: RoleName::new(role).expect("valid"),
    })
}

fn check(facts: &PolicySnapshot, row: &RelationRow) -> Result<(), RowError> {
    check_row(&support::policy(), facts, row)
}

#[test]
fn every_row_of_the_fixture_may_be_written_except_those_a_personal_organization_refuses() {
    let fixture = support::fixture();
    let facts = fixture.snapshot();
    let outside_the_personal_organization = ["r-self-invite", "r-notes-bridge", "r-notes-foreign"];
    // An agent given an owner's role, and a bridge given a member's.
    let wrong_holder = ["r-org-lead-owner", "r-gen-mirror", "r-des-reviewer-member"];

    for row in facts.rows() {
        let id = row.id.as_str();
        let expected = if outside_the_personal_organization.contains(&id) {
            Err(RowError::PersonalOrganization)
        } else if wrong_holder.contains(&id) {
            Err(RowError::HolderKind)
        } else if id == "r-org-odd" {
            Err(RowError::PrincipalKind)
        } else if id == "r-dm-mina-mod" {
            // A moderator of a DM she is not in.
            Err(RowError::RequiresRole)
        } else {
            Ok(())
        };
        assert_eq!(check(&facts, row), expected, "{}", row.id);
    }
}

#[test]
fn a_row_names_a_known_role_that_is_given_on_its_object_s_kind() {
    let facts = support::fixture().snapshot();

    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                principal("prn-theo"),
                "conversation.janitor",
                DESIGN
            )
        ),
        Err(RowError::UnknownRole)
    );
    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                principal("prn-theo"),
                "conversation.member",
                HARBOR
            )
        ),
        Err(RowError::RoleNotForObject)
    );
    assert_eq!(
        check(
            &facts,
            &row("r-new", principal("prn-theo"), "organization.owner", DESIGN)
        ),
        Err(RowError::RoleNotForObject)
    );
    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                principal("prn-theo"),
                "conversation.member",
                "org-harbor/hologram/h1"
            )
        ),
        Err(RowError::UnknownResourceKind)
    );
}

#[test]
fn a_row_s_subject_is_a_known_principal_of_the_same_scope() {
    let facts = support::fixture().snapshot();

    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                principal("prn-nobody"),
                "conversation.member",
                DESIGN
            )
        ),
        Err(RowError::UnknownPrincipal)
    );
    // A person of the personal organization, and the home owner, are not in
    // the team organization.
    for outsider in ["prn-mina-self", "prn-home-mina"] {
        assert_eq!(
            check(
                &facts,
                &row("r-new", principal(outsider), "conversation.member", DESIGN)
            ),
            Err(RowError::Scope),
            "{outsider}"
        );
    }
    assert_eq!(
        check(
            &facts,
            &row("r-new", principal("prn-odd"), "conversation.member", DESIGN)
        ),
        Err(RowError::PrincipalKind)
    );
}

#[test]
fn a_role_is_given_only_to_the_kinds_of_principal_that_may_hold_it() {
    let facts = support::fixture().snapshot();

    for (subject, role, on) in [
        ("prn-lead", "organization.owner", HARBOR),
        ("prn-lead", "conversation.member", DESIGN),
        ("prn-lead", "conversation.moderator", DESIGN),
        ("prn-mirror", "conversation.member", DESIGN),
        ("prn-theo", "agent.seat", DESIGN),
        ("prn-theo", "invite.join", HARBOR),
        ("prn-invite-1", "organization.member", HARBOR),
    ] {
        assert_eq!(
            check(&facts, &row("r-new", principal(subject), role, on)),
            Err(RowError::HolderKind),
            "{subject} as {role}"
        );
    }
    assert_eq!(
        check(
            &facts,
            &row("r-new", principal("prn-lead"), "agent.seat", DESIGN)
        ),
        Ok(())
    );
    assert_eq!(
        check(
            &facts,
            &row("r-new", principal("prn-lead"), "agent.uploader", DESIGN)
        ),
        Ok(())
    );
}

#[test]
fn a_role_that_requires_another_is_given_only_beside_it() {
    let facts = support::fixture().snapshot();
    const DM: &str = "org-harbor/conversation/dm-theo-zoe";

    // Mina is a member of the design channel and not of the DM.
    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                principal("prn-mina"),
                "conversation.moderator",
                DESIGN
            )
        ),
        Ok(())
    );
    assert_eq!(
        check(
            &facts,
            &row("r-new", principal("prn-mina"), "conversation.moderator", DM)
        ),
        Err(RowError::RequiresRole)
    );
    // Given to a set, it is written without asking who in the set is a
    // member: that is asked of each of them when the row is read.
    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                set(HARBOR, "organization.owner"),
                "conversation.moderator",
                DESIGN
            )
        ),
        Ok(())
    );
}

#[test]
fn a_personal_organization_takes_rows_only_for_its_person_and_their_agents() {
    let facts = support::fixture().snapshot();

    for admitted in [
        ("prn-mina-self", "conversation.member"),
        ("prn-self-lead", "agent.seat"),
    ] {
        assert_eq!(
            check(
                &facts,
                &row("r-new", principal(admitted.0), admitted.1, NOTES)
            ),
            Ok(())
        );
    }
    for refused in [
        ("prn-self-bridge", "conversation.member"),
        ("prn-self-invite", "conversation.viewer"),
        ("prn-foreign-agent", "agent.seat"),
    ] {
        assert_eq!(
            check(
                &facts,
                &row("r-new", principal(refused.0), refused.1, NOTES)
            ),
            Err(RowError::PersonalOrganization),
            "{}",
            refused.0
        );
    }
}

#[test]
fn a_set_names_a_role_held_on_its_own_object_in_the_same_scope() {
    let facts = support::fixture().snapshot();

    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                set(HARBOR, "organization.member"),
                "conversation.open",
                DESIGN
            )
        ),
        Ok(())
    );
    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                set(HARBOR, "conversation.member"),
                "conversation.open",
                DESIGN
            )
        ),
        Err(RowError::SetRoleNotForObject)
    );
    assert_eq!(
        check(
            &facts,
            &row(
                "r-new",
                set("org-mina/organization/org-mina", "organization.owner"),
                "conversation.open",
                DESIGN
            )
        ),
        Err(RowError::Scope)
    );
}

#[test]
fn an_object_carries_a_bounded_number_of_set_rows() {
    let mut facts = support::fixture().snapshot();
    for index in 0..MAX_SET_ROWS {
        facts.add_row(row(
            &format!("r-set-{index}"),
            set(HARBOR, "organization.member"),
            "conversation.open",
            DESIGN,
        ));
    }

    assert_eq!(
        check(
            &facts,
            &row(
                "r-one-more",
                set(HARBOR, "organization.viewer"),
                "conversation.open_read",
                DESIGN
            )
        ),
        Err(RowError::TooManySetRows)
    );
    // Rewriting a row that is already there adds nothing.
    assert_eq!(
        check(
            &facts,
            &row(
                "r-set-0",
                set(HARBOR, "organization.member"),
                "conversation.open",
                DESIGN
            )
        ),
        Ok(())
    );
}
