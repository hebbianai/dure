//! Seats for this box's agents that no screen placed (#1246).
//!
//! A phone that remembers a computer's sidebar draws only the rows that
//! sidebar seats, in a group its group order names; it counts the rest as
//! hidden (`mobile/src/allSessions.ts`). The screen seats every agent it
//! knows, in a pane or among the agents it has not opened
//! (`src/lib/hub/sidebarLayout.ts`). A host that outlives the screen also
//! knows agents the screen never saw, such as one started while the app was
//! closed. It names them ([`super::host::UnplacedAgents`]), and [`seat`]
//! puts each where the desktop puts an agent it has not opened, so a phone
//! already in use lists it.
//!
//! No removed row comes back this way: only an agent that runs, or rests until
//! a message wakes it (#3928), or that was stopped, not removed, with its last
//! turn in a cloud unconfirmed (#4607), is named.

use super::layout::{SessionPlacement, SidebarLayout};
use dure_hub_protocol::catalog::SessionPresentation;

/// The group the desktop lists an agent in that no pane shows
/// (`UNOPENED_DESKTOP` in `src/lib/hub/sidebarLayout.ts`). It is the Korean
/// source text because phones translate it by that key; both sides read
/// `testdata/unplaced-seats-v1.json`.
pub const UNOPENED_DESKTOP: &str = "열리지 않은 에이전트";

/// One of this box's sessions, by the pair Hmux names it with.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub session_id: String,
    pub workspace_id: String,
}

/// An agent of this box that its host lists and names for a seat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnplacedAgent {
    /// The key its row is listed under: its current Hmux session's id, or a
    /// chat agent's id.
    pub key: String,
    pub agent_id: String,
    /// The name somebody gave it, else the one its Run was given.
    pub title: String,
    /// Its project's name. Empty when nothing names one.
    pub project: String,
    pub provider: String,
    pub manager: Option<RowManager>,
}

/// Who manages an agent, as its row names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowManager {
    /// Another agent, by its id.
    Agent(String),
    /// The plain shell its Run started from, by the session id that shell's
    /// row is listed under.
    Session(String),
}

/// Seat each of `agents` that `layout` does not seat yet.
///
/// An agent whose seat names it under another key, the session it ran in
/// before a rehost, an account switch or a restart, takes that seat along:
/// it keeps its place. Any other goes to the end of [`UNOPENED_DESKTOP`],
/// after the screen's own rows there, and that group joins the group order
/// when it is missing: a phone hides a seat in a group the order does not
/// name, and the desktop names this group only while it has a row there.
///
/// A layout no screen published stays unpublished: a phone would replace
/// the sidebar it remembers with these seats alone.
pub fn seat(layout: &mut SidebarLayout, agents: Vec<UnplacedAgent>) {
    if !layout.is_published() {
        return;
    }
    seat_all(layout, agents);
}

/// The seats [`seat`] would give `agents`, for rows that no screen ever
/// arranged, such as a full Host's own hub's (#2247): what each row is
/// called, whose agent it is and who manages it. It is a sidebar of its
/// own, which rows are presented from and no catalog carries, so a phone
/// keeps the layout it remembers.
#[must_use]
pub fn names(agents: Vec<UnplacedAgent>) -> SidebarLayout {
    let mut names = SidebarLayout::default();
    seat_all(&mut names, agents);
    names
}

fn seat_all(layout: &mut SidebarLayout, agents: Vec<UnplacedAgent>) {
    for agent in agents {
        if layout.placements.contains_key(&agent.key) {
            continue;
        }
        if let Some(previous) = seat_naming(layout, &agent.agent_id)
            && let Some(kept) = layout.placements.remove(&previous)
        {
            layout.placements.insert(agent.key, kept);
            continue;
        }
        let order = layout
            .placements
            .values()
            .filter(|seat| seat.desktop == UNOPENED_DESKTOP)
            .map(|seat| seat.order.saturating_add(1))
            .max()
            .unwrap_or(0);
        if !layout
            .desktop_order
            .iter()
            .any(|desktop| desktop == UNOPENED_DESKTOP)
        {
            layout.desktop_order.push(UNOPENED_DESKTOP.to_string());
        }
        let key = agent.key.clone();
        layout.placements.insert(key, unopened(agent, order));
    }
}

/// The seat of the agent `agent_id`, listed under `key`: its own, or the one
/// that names it under another key, which [`seat`] gives it.
#[must_use]
pub fn seat_of<'a>(
    layout: &'a SidebarLayout,
    key: &str,
    agent_id: &str,
) -> Option<&'a SessionPlacement> {
    layout
        .placements
        .get(key)
        .or_else(|| layout.placements.get(&seat_naming(layout, agent_id)?))
}

/// The key of a seat that names `agent_id`, the first in key order when
/// several do, so every catalog picks the same one.
fn seat_naming(layout: &SidebarLayout, agent_id: &str) -> Option<String> {
    layout
        .placements
        .iter()
        .filter(|(_, seat)| {
            seat.presentation
                .as_ref()
                .and_then(|presentation| presentation.agent_id.as_deref())
                == Some(agent_id)
        })
        .map(|(key, _)| key)
        .min()
        .cloned()
}

/// The seat the desktop gives an agent it has not opened, as far as this
/// box's host knows it: no branch, and no state until the screen observes
/// one.
fn unopened(agent: UnplacedAgent, order: u32) -> SessionPlacement {
    let (manager_agent_id, manager_session_id) = match agent.manager {
        Some(RowManager::Agent(manager)) => (Some(manager), None),
        Some(RowManager::Session(session)) => (None, Some(session)),
        None => (None, None),
    };
    SessionPlacement {
        desktop: UNOPENED_DESKTOP.to_string(),
        project: agent.project.clone(),
        title: agent.title,
        order,
        branch: None,
        presentation: Some(SessionPresentation {
            kind: Some("agent".to_string()),
            provider: Some(agent.provider),
            project_name: (!agent.project.is_empty()).then_some(agent.project),
            agent_id: Some(agent.agent_id),
            manager_agent_id,
            manager_session_id,
            ..SessionPresentation::default()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::catalog::CatalogLayout;
    use serde::Deserialize;
    use std::collections::HashMap;

    /// The table the desktop's sidebar and the phone's listing read too.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Vector {
        schema_version: u16,
        unopened_desktop: String,
        kept: SidebarLayout,
        unplaced: Vec<VectorAgent>,
        catalog_layout: CatalogLayout,
        rows: Vec<serde_json::Value>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct VectorAgent {
        key: String,
        agent_id: String,
        title: String,
        project: String,
        provider: String,
        #[serde(default)]
        manager_agent_id: Option<String>,
    }

    fn vector() -> Vector {
        serde_json::from_str(include_str!("../testdata/unplaced-seats-v1.json")).unwrap()
    }

    fn agent(key: &str, agent_id: &str) -> UnplacedAgent {
        UnplacedAgent {
            key: key.to_string(),
            agent_id: agent_id.to_string(),
            title: format!("{agent_id} title"),
            project: "dure".to_string(),
            provider: "claude".to_string(),
            manager: None,
        }
    }

    fn placed(desktop: &str, order: u32, agent_id: Option<&str>) -> SessionPlacement {
        SessionPlacement {
            desktop: desktop.to_string(),
            project: "dure".to_string(),
            title: "Placed".to_string(),
            order,
            branch: Some("main".to_string()),
            presentation: agent_id.map(|agent_id| SessionPresentation {
                agent_id: Some(agent_id.to_string()),
                ..SessionPresentation::default()
            }),
        }
    }

    /// The desktop, the phone and the hub name the group the same way, and
    /// the kept sidebar of the table becomes the layout the phone's test
    /// lists from.
    #[test]
    fn the_shared_table_seats_its_agents_in_the_unopened_group() {
        let vector = vector();
        assert_eq!(vector.schema_version, 1);
        assert_eq!(vector.unopened_desktop, UNOPENED_DESKTOP);
        assert_eq!(vector.rows.len(), vector.unplaced.len() + 1);
        let mut layout = vector.kept;
        let agents = vector
            .unplaced
            .into_iter()
            .map(|agent| UnplacedAgent {
                key: agent.key,
                agent_id: agent.agent_id,
                title: agent.title,
                project: agent.project,
                provider: agent.provider,
                manager: agent.manager_agent_id.map(RowManager::Agent),
            })
            .collect();
        seat(&mut layout, agents);
        assert_eq!(layout.to_catalog_layout(), Some(vector.catalog_layout));
    }

    /// A chat agent and a terminal agent that nobody placed each get a seat,
    /// after the screen's own unopened rows, titled by their Run's name and
    /// naming who manages them.
    #[test]
    fn agents_nobody_placed_are_seated_after_the_screens_unopened_rows() {
        let mut layout = SidebarLayout {
            placements: HashMap::from([
                ("session-open".to_string(), placed("Workspace", 0, None)),
                (
                    "session-unopened".to_string(),
                    placed(UNOPENED_DESKTOP, 4, None),
                ),
            ]),
            desktop_order: vec!["Workspace".to_string(), UNOPENED_DESKTOP.to_string()],
            ..SidebarLayout::default()
        };
        let mut worker = agent("session-worker", "agent-worker");
        worker.manager = Some(RowManager::Agent("agent-lead".to_string()));
        let mut chat = agent("agent-chat", "agent-chat");
        chat.manager = Some(RowManager::Session("session-shell".to_string()));
        chat.project = String::new();

        seat(&mut layout, vec![worker, chat]);

        assert_eq!(
            layout.desktop_order,
            ["Workspace", UNOPENED_DESKTOP],
            "a group already named is not named twice"
        );
        let worker = &layout.placements["session-worker"];
        assert_eq!(
            (worker.desktop.as_str(), worker.order, worker.title.as_str()),
            (UNOPENED_DESKTOP, 5, "agent-worker title")
        );
        assert_eq!(worker.project, "dure");
        assert_eq!(worker.branch, None);
        let presentation = worker.presentation.as_ref().unwrap();
        assert_eq!(presentation.agent_id.as_deref(), Some("agent-worker"));
        assert_eq!(presentation.manager_agent_id.as_deref(), Some("agent-lead"));
        assert_eq!(presentation.manager_session_id, None);
        assert_eq!(presentation.kind.as_deref(), Some("agent"));
        assert_eq!(presentation.provider.as_deref(), Some("claude"));
        assert_eq!(presentation.project_name.as_deref(), Some("dure"));
        assert_eq!(presentation.display_state, None);

        let chat = &layout.placements["agent-chat"];
        assert_eq!(chat.order, 6);
        let presentation = chat.presentation.as_ref().unwrap();
        assert_eq!(
            presentation.manager_session_id.as_deref(),
            Some("session-shell")
        );
        assert_eq!(presentation.manager_agent_id, None);
        assert_eq!(
            presentation.project_name, None,
            "no project is named, not an empty one"
        );
    }

    /// The desktop names the group only while it has a row there. A phone
    /// hides a seat in a group the order does not name, so the hub names it.
    #[test]
    fn the_unopened_group_joins_an_order_that_lacks_it() {
        let mut layout = SidebarLayout {
            placements: HashMap::from([("session-open".to_string(), placed("Workspace", 0, None))]),
            desktop_order: vec!["Workspace".to_string()],
            ..SidebarLayout::default()
        };
        seat(&mut layout, vec![agent("session-new", "agent-new")]);
        assert_eq!(layout.desktop_order, ["Workspace", UNOPENED_DESKTOP]);
        assert_eq!(layout.placements["session-new"].order, 0);
    }

    /// An agent that runs in a new session since its seat was kept keeps its
    /// place: the seat moves to the session its row is listed under now.
    #[test]
    fn a_kept_seat_follows_its_agent_to_its_new_session() {
        let mut layout = SidebarLayout {
            placements: HashMap::from([(
                "session-before".to_string(),
                placed("Workspace", 3, Some("agent-moved")),
            )]),
            desktop_order: vec!["Workspace".to_string()],
            ..SidebarLayout::default()
        };
        seat(&mut layout, vec![agent("session-after", "agent-moved")]);
        assert_eq!(layout.placements.len(), 1);
        assert_eq!(
            layout.placements["session-after"],
            placed("Workspace", 3, Some("agent-moved"))
        );
        assert_eq!(
            layout.desktop_order,
            ["Workspace"],
            "no group is added for a seat that moved"
        );
    }

    /// An agent's seat is the one it would be given: its own, else the seat
    /// that names it under another key.
    #[test]
    fn an_agents_seat_is_the_one_it_would_be_given() {
        let layout = SidebarLayout {
            placements: HashMap::from([
                (
                    "session-before".to_string(),
                    placed("Workspace", 3, Some("agent-moved")),
                ),
                ("session-open".to_string(), placed("Workspace", 0, None)),
            ]),
            desktop_order: vec!["Workspace".to_string()],
            ..SidebarLayout::default()
        };
        assert_eq!(
            seat_of(&layout, "session-after", "agent-moved"),
            Some(&placed("Workspace", 3, Some("agent-moved")))
        );
        assert_eq!(
            seat_of(&layout, "session-open", "agent-moved"),
            Some(&placed("Workspace", 0, None))
        );
        assert_eq!(seat_of(&layout, "session-after", "agent-other"), None);
    }

    /// With no layout to add to, the hub sends none: a phone keeps the
    /// sidebar it remembers rather than one made of these seats alone.
    #[test]
    fn a_layout_nobody_published_gets_no_seats() {
        let mut layout = SidebarLayout::default();
        seat(&mut layout, vec![agent("session-new", "agent-new")]);
        assert_eq!(layout, SidebarLayout::default());
        assert_eq!(layout.to_catalog_layout(), None);
    }

    /// An agent the layout already seats keeps its seat as it is.
    #[test]
    fn a_seated_agent_is_left_where_it_is() {
        let mut layout = SidebarLayout {
            placements: HashMap::from([("session-open".to_string(), placed("Workspace", 0, None))]),
            desktop_order: vec!["Workspace".to_string()],
            ..SidebarLayout::default()
        };
        let before = layout.clone();
        seat(&mut layout, vec![agent("session-open", "agent-open")]);
        assert_eq!(layout, before);
    }
}
