// The person's personal workspace (#2651) in the Channels QA fixture: its
// first page on a computer that runs a few agents, one of them in a server's
// project, and a channel its person made with two of them. The agents and
// projects are the app's own (`useStore`), which the workspace offers.
import type { TeamAgent, TeamListedConversation, TeamMessage, TeamPrincipal } from "@/lib/team/teamModel";
import type { TeamChannelsApp, Written } from "@/qa/teamChannelsWritten";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent, AgentActivity, Project } from "@/types";

/** The person, and what the core grants them in their own workspace. */
export interface PersonalPerson {
	person: TeamPrincipal;
	organizationActions: readonly string[];
	conversationActions: readonly string[];
}

const HERE: Project = { id: "pr-dure", name: "dure", path: "/Users/mina/dure", kind: "local", isRepo: true };
const SERVER: Project = { id: "pr-lab", name: "lab", path: "/srv/lab", kind: "ssh", sshHostId: "lab", isRepo: true };

const agent = (id: string, displayName: string, extra: Partial<Agent> = {}) =>
	agentFixture({ id, name: id, displayName, projectId: HERE.id, provider: "claude", ...extra });

/** Forty agents, as someone who runs leads has: three leads, each with the
 * workers it started, some of them done. */
function crowd(): TeamChannelsApp {
	const leads = ["Release lead", "Docs lead", "Platform lead"];
	const verbs = ["Fix", "Review", "Port", "Test", "Draft"];
	const things = ["login", "billing", "search", "sync", "export", "onboarding", "release notes", "docs"];
	const agents = leads.map((name, index) => agent(`ag-lead-${index}`, name));
	for (let index = 3; index < 40; index += 1)
		agents.push(
			agent(`ag-${index}`, `${verbs[index % 5]} ${things[index % 8]}`, {
				runParent: { agentId: `ag-lead-${index % 3}` },
				...(index % 4 === 0 ? { provider: "codex" as const } : {}),
			}),
		);
	const states: readonly AgentActivity[] = ["working", "waiting", "working", "exited"];
	const agentActivity: Record<string, AgentActivity> = {};
	for (const [index, each] of agents.entries()) agentActivity[each.id] = index < 3 ? "working" : states[index % 4];
	return { projects: [HERE, SERVER], agents, agentActivity };
}

function app(): TeamChannelsApp {
	return {
		projects: [HERE, SERVER],
		agents: [
			agent("ag-release", "Release lead"),
			agent("ag-docs", "Docs", { provider: "codex" }),
			agent("ag-login", "Fix the login redirect", { runParent: { agentId: "ag-release" } }),
			agent("ag-triage", "Triage"),
			agent("ag-lab", "Lab runner", { projectId: SERVER.id }),
		],
		agentActivity: {
			"ag-release": "working",
			"ag-docs": "waiting",
			"ag-login": "working",
			"ag-triage": "exited",
			"ag-lab": "working",
		},
	};
}

/** The workspace before its first channel; `many`, on a computer that runs
 * forty agents. */
export function personalFixture({ person, organizationActions }: PersonalPerson, { many = false } = {}): Written {
	return {
		snapshot: {
			viewer: person.id,
			organizations: [{ id: "o-personal", name: person.name, personal: true, granted: organizationActions }],
			organizationMembers: new Map([["o-personal", [person.id]]]),
			directory: new Map([[person.id, person]]),
			conversations: new Map([["o-personal", []]]),
			members: new Map(),
			messages: new Map(),
			milestones: new Map(),
		},
		app: many ? crowd() : app(),
	};
}

/** Today at `hour:minute`, local time. */
function at(hour: number, minute: number): number {
	const date = new Date();
	date.setHours(hour, minute, 0, 0);
	return date.getTime();
}

/** A channel its person made with two of the agents, who have posted. */
export function personalChannelFixture(given: PersonalPerson): Written {
	const { person, conversationActions } = given;
	const first = personalFixture(given);
	const agent = (id: string, name: string, handle: string, extra: Partial<TeamAgent>): TeamPrincipal => ({
		kind: "agent",
		id,
		name,
		handle,
		owner: person.id,
		provider: "claude",
		state: "waiting",
		...extra,
	});
	const release = agent("a-local-release", "Release lead", "release-lead", { state: "working", agentId: "ag-release" });
	const docs = agent("a-local-docs", "Docs", "docs", { provider: "codex", agentId: "ag-docs" });
	const post = (seq: number, author: string, minute: number, body: string, extra: Partial<TeamMessage> = {}): TeamMessage => ({
		id: `c-launch:${seq}`,
		conversation: "c-launch",
		seq,
		author,
		body,
		mentions: [],
		clientId: `personal-${seq}`,
		createdAtMs: at(9, minute),
		replies: 0,
		shownAs: author === person.id ? "local" : "agent",
		...extra,
	});
	const launch: Omit<TeamListedConversation, "key"> = {
		conversation: { id: "c-launch", kind: "channel", visibility: "open", name: "launch", lastSeq: 3 },
		lastReadSeq: 3,
		unread: 0,
		mentions: 0,
		granted: conversationActions,
	};
	return {
		...first,
		snapshot: {
			...first.snapshot,
			organizationMembers: new Map([["o-personal", [person.id, release.id, docs.id]]]),
			directory: new Map([person, release, docs].map((each) => [each.id, each] as const)),
			conversations: new Map([["o-personal", [launch]]]),
			members: new Map([["c-launch", [person.id, release.id, docs.id]]]),
			messages: new Map([
				[
					"c-launch",
					[
						post(1, person.id, 2, "@release-lead @docs we ship 0.2.150 today. Post here as you go.", {
							mentions: [release.id, docs.id],
						}),
						post(2, release.id, 6, "The build is green. Notarization is waiting on Apple; I'll post when it clears."),
						post(3, docs.id, 11, "The release notes are drafted. Two lines need your call before they go out."),
					],
				],
			]),
		},
		start: { organization: "o-personal", conversation: "c-launch" },
	};
}
