import type { CensusModel } from "../src/censusView";
import type { HubProbeSession } from "../src/ipc";
import { queueKey } from "../src/chatQueue";
import { heldRowKey, hostGroupId } from "../src/hostAccounts";
import { dismissedTurnKey } from "../src/homeProjection";
import { loadHomeViewOptions } from "../src/homeViewPreferences";

const names = [
	"계속 진행해",
	"Inspect attached image",
	"Figma 디자인대로 UI 구현하기",
	"fix uiux",
	"개선된 frontend 아키텍처 구현",
	"브라우저 CLI 연결하기",
];
const sessions: HubProbeSession[] = Array.from({ length: 40 }, (_, index) => ({
	session_id: `qa-${index}`,
	session_name: names[index % names.length],
	workspace_id: "qa",
	session_class: "standalone",
	lifecycle: "ready",
	provider_id: ["codex", "claude", "pi", "kimi"][index % 4],
	runner_principal: "qa",
	runner_instance: "i",
	channel_epoch: "e",
	host_instance_id: "h",
	terminal_epoch: "t",
	capabilities: [],
	ready: true,
	box_id: "this-laptop",
	box_label: "QA Mac",
	presentation: {
		pinned: index === 12 || index === 36,
		projectId: index % 2 ? "p1" : "p2",
		projectName: index % 2 ? "Dure" : "Website",
		kind: "agent",
		provider: ["codex", "claude", "pi", "kimi"][index % 4],
		cwd: `/qa/project-${index % 2}`,
		detail:
			index % 2
				? "worktree/fix-uiux"
				: "현재 저장소의 아키텍처를 확인하고 있어요",
		detailSource: index % 2 ? "location" : "activity",
		activityAt: Date.now() - (index + 1) * 180_000,
		displayState:
			index < 3 ? "waiting" : index % 5 === 0 ? "blocked" : "working",
		git: {
			worktree: index % 3 ? 0 : 51,
			committed: 0,
			ahead: 0,
			behind: index % 3 ? 6 : 0,
		},
	},
}));
// A session still starting stays in its place with its real state.
sessions[11] = {
	...sessions[11],
	ready: false,
	lifecycle: "starting",
	presentation: { ...sessions[11].presentation, displayState: "connecting" },
};
// Ended agents fold into the Space's closed "Ended" at the bottom: two whose
// sessions the computer lists as exited, a lead and the worker it managed,
// and one the desktop reports Exited while its session still stands. The
// computer reads the last conversation of the two that exited (#844).
const ended = (index: number, patch: Partial<HubProbeSession> = {}) => {
	sessions[index] = {
		...sessions[index],
		ready: false,
		lifecycle: "exited",
		last_conversation: true,
		...patch,
		presentation: { ...sessions[index].presentation, displayState: "exited", ...patch.presentation },
	};
};
ended(6, { presentation: { agentId: "qa-lead" } });
ended(7, { presentation: { agentId: "qa-worker", managerAgentId: "qa-lead" } });
ended(9, { ready: true, lifecycle: "ready", last_conversation: false });
// Needs you: an approval the computer carried and answers from the phone, and
// an agent waiting for an answer. The other blocked rows wait without content.
sessions[5] = {
	...sessions[5],
	approval_answer: true,
	presentation: {
		...sessions[5].presentation,
		approval: {
			attentionId: "qa-approval",
			request: {
				toolName: "Bash",
				summary: "pnpm --dir mobile test -- src/homeNeedsYou.test.ts",
				choices: ["approve", "deny"],
				dialogName: "approve Bash: pnpm --dir mobile test -- src/homeNeedsYou.test.ts",
			},
		},
	},
};
sessions[8] = {
	...sessions[8],
	presentation: { ...sessions[8].presentation, displayState: "input" },
};
// Two agents on one expired login that the computer's recovery is moving to
// another account: they read connecting, say why, and need no one.
for (const index of [3, 4])
	sessions[index] = {
		...sessions[index],
		presentation: {
			...sessions[index].presentation,
			displayState: "connecting",
			switchingAccount: true,
		},
	};
// Recently finished: the three idle agents serve their conversation; two have
// an answer, so two cards stand and the third stays in the list only.
for (const index of [0, 1, 2])
	sessions[index] = { ...sessions[index], conversation: true };
const finishedAnswers = {
	[queueKey("qa", "this-laptop", "qa", "qa-0")]:
		"Shipped the Recently finished section; 1195 mobile tests pass.",
	[queueKey("qa", "this-laptop", "qa", "qa-1")]:
		"The flaky test was a timing race in the census loop, now fixed and covered by a regression test that waits for the second catalog read.",
};

/**
 * Whose results the finished agents are, for the design captures (#1958):
 * the two answered agents above (`few`), the founder's case, where the
 * second is a worker a lead manages ("dure lead" › "roadmap-1804") beside
 * two of the person's own agents with an answer, or two chat-owned agents,
 * which serve no transcript, beside a terminal one (`chat`).
 */
export type FinishedScenario = "few" | "founder" | "chat";

function withFinished(
	sessions: HubProbeSession[],
	scenario: FinishedScenario,
): { sessions: HubProbeSession[]; answers: Record<string, string> } {
	if (scenario === "few") return { sessions, answers: finishedAnswers };
	const rows = [...sessions];
	const at = (index: number, patch: Partial<HubProbeSession>) => {
		rows[index] = {
			...rows[index],
			...patch,
			presentation: { ...rows[index].presentation, ...patch.presentation },
		};
	};
	if (scenario === "chat") {
		const chat = { session_class: "chat_owned", workspace_id: "", terminal_epoch: "", conversation: false, agent_chat: true };
		at(0, { ...chat, session_name: "Release notes", provider_id: "claude", presentation: { provider: "claude" } });
		at(2, { ...chat, session_name: "모바일 홈 다듬기", provider_id: "codex", presentation: { provider: "codex" } });
		return {
			sessions: rows,
			answers: {
				...finishedAnswers,
				[queueKey("qa", "this-laptop", "", "qa-0")]:
					"The release notes are ready: 14 changes, grouped by what people will notice first.",
				[queueKey("qa", "this-laptop", "", "qa-2")]:
					"홈 화면의 여백과 카드 순서를 정리했고, 테스트가 모두 통과했어요.",
			},
		};
	}
	at(13, {
		session_name: "dure lead",
		presentation: { agentId: "qa-dure-lead", displayState: "working" },
	});
	at(1, {
		session_name: "roadmap-1804",
		presentation: { agentId: "qa-roadmap-1804", managerAgentId: "qa-dure-lead" },
	});
	return {
		sessions: rows,
		answers: {
			...finishedAnswers,
			[queueKey("qa", "this-laptop", "qa", "qa-1")]:
				"Slice done: dure send reaches a Chat agent with no app open; PR #1897 merged.",
			[queueKey("qa", "this-laptop", "qa", "qa-2")]:
				"Matched the Figma frame: cards, spacing and the empty state are in.",
		},
	};
}
/**
 * How many agents ended, for the design captures: none, the few above, or
 * many, every agent in the first Space past the ones that wait, have a result
 * or are pinned.
 */
export type EndedScenario = "none" | "few" | "many";

/**
 * How many agents rest for over an hour, for the design captures: none, or a
 * few in the first Space (`withIdle`). Many is the founder's case on its own
 * listing (`createCatchtypeFixture`).
 */
export type IdleScenario = "none" | "few" | "many";

/**
 * How many agents' unsent text holds the messages sent to them while their
 * computer waits on the person for it (#1036): none, the one waiting for an
 * answer above, or many beside it.
 */
export type HeldScenario = "none" | "few" | "many";

/**
 * How many agents wait for their usage limit to reset on their own account
 * (#1329): none, a few that recovery keeps there (pinned, an account not
 * allowed for recovery (#1490), or no other account in their organization),
 * or many, with a plain wait, the provider's default account, a long account
 * name and a reset on another day beside them.
 */
export type RecoveryScenario = "none" | "few" | "many";

const HOUR = 60 * 60 * 1000;

/** A row the desktop reports in `displayState`, last active `hours` ago. */
function resting(
	row: HubProbeSession,
	displayState: "waiting" | "unknown",
	hours: number,
	presentation: HubProbeSession["presentation"] = {},
): HubProbeSession {
	return {
		...row,
		presentation: {
			...row.presentation,
			displayState,
			activityAt: Date.now() - hours * HOUR,
			...presentation,
		},
	};
}

/** A few agents in the first Space at rest for over an hour: an import that
 * reads Status unavailable, a wait with a result older than a day, and a
 * lead resting with the worker it manages. */
function withIdle(sessions: HubProbeSession[], scenario: IdleScenario): HubProbeSession[] {
	if (scenario === "none") return sessions;
	const rows = [...sessions];
	rows[3] = resting(rows[3], "unknown", 20);
	rows[4] = resting(rows[4], "waiting", 30);
	rows[13] = resting(rows[13], "waiting", 26, { agentId: "qa-idle-lead" });
	rows[14] = resting(rows[14], "unknown", 3, {
		agentId: "qa-idle-worker",
		managerAgentId: "qa-idle-lead",
	});
	return rows;
}

/** Agents whose computer waits on the person for messages unsent text
 * holds: an input wait with the count beside it, from 624 messages over 18
 * hours to just one. */
function withHeld(sessions: HubProbeSession[], scenario: HeldScenario): HubProbeSession[] {
	if (scenario === "none") return sessions;
	const held = scenario === "few" ? [[8, 6]] : [[8, 624], [10, 42], [15, 1]];
	const rows = [...sessions];
	for (const [index, count] of held)
		rows[index] = {
			...rows[index],
			presentation: { ...rows[index].presentation, displayState: "input", heldPrompts: count },
		};
	return rows;
}

/** Agents whose computer's recovery waits for their usage limit to reset,
 * each with the switch that keeps it on its account. */
function withRecovery(sessions: HubProbeSession[], scenario: RecoveryScenario): HubProbeSession[] {
	if (scenario === "none") return sessions;
	const at = (hours: number) => Date.now() + hours * HOUR;
	const waits: [number, HubProbeSession["presentation"]][] = [
		[16, { continuesAtMs: at(2), heldReason: "other_organization", heldAccount: "Work" }],
		[17, { continuesAtMs: at(2), heldReason: "unlisted", heldAccount: "Personal", recoveryPinned: true }],
		[18, { continuesAtMs: at(3), heldReason: "pinned", heldAccount: "Work backup", recoveryPinned: true }],
	];
	if (scenario === "many")
		waits.push(
			[20, { continuesAtMs: at(1) }],
			[22, { continuesAtMs: at(4), heldReason: "pinned", recoveryPinned: true }],
			[24, {
				continuesAtMs: at(30),
				heldReason: "other_organization",
				heldAccount: "Personal Max (team-research@example.com)",
			}],
		);
	const rows = [...sessions];
	for (const [index, presentation] of waits)
		rows[index] = {
			...rows[index],
			ready: true,
			lifecycle: "ready",
			presentation: {
				...rows[index].presentation,
				displayState: "error",
				agentId: `qa-agent-${index}`,
				agentSettings: ["notifications_muted", "recovery_pinned"],
				account: { label: presentation?.heldAccount },
				...presentation,
			},
		};
	return rows;
}

function withEnded(scenario: EndedScenario): HubProbeSession[] {
	if (scenario === "few") return sessions;
	if (scenario === "none")
		return sessions.map((row) =>
			row.lifecycle === "exited" || row.presentation?.displayState === "exited"
				? { ...row, ready: true, lifecycle: "ready", presentation: { ...row.presentation, displayState: "waiting" } }
				: row,
		);
	return sessions.map((row, index) =>
		index > 12 && index < 35 && index % 5 !== 0
			? { ...row, ready: false, lifecycle: "exited", presentation: { ...row.presentation, displayState: "exited" } }
			: row,
	);
}

export function createHomeFixture(
	scenario: EndedScenario = "few",
	idle: IdleScenario = "none",
	held: HeldScenario = "none",
	recovery: RecoveryScenario = "none",
	finished: FinishedScenario = "few",
): CensusModel {
	const { sessions, answers } = withFinished(
		withRecovery(withHeld(withIdle(withEnded(scenario), idle), held), recovery),
		finished,
	);
	return {
		census: [],
		hubs: [{ hubId: "qa", hubLabel: "QA Mac", reachable: true, sessions }],
		failures: [],
		busy: false,
		emptyMessage: "",
		layout: {
			desktop_order: ["Dure", "Personal"],
			placements: Object.fromEntries(
				sessions.map((row, index) => [
					row.session_id,
					{
						desktop: index < 35 ? "Dure" : "Personal",
						project: index % 2 ? "Dure" : "Website",
						order: index,
						branch: index % 3 ? "agent/codex-15" : "terminal-parsing",
					},
				]),
			),
		},
		viewOptions: loadHomeViewOptions(),
		finishedAnswers: answers,
	};
}

/** The titles of the founder's imported catchtype agents (#924): their
 * briefs, and the worktree folders of the rest. */
const CATCHTYPE_IMPORTS = [
	"Read signing brief",
	"Read Catchtype task brief",
	"Read engine grammar brief",
	"video",
	"biz",
	"android",
	"linux-3",
	"engine-2",
	"screen-check",
	"corpus",
	"hanyeong",
	"hanyeong",
];

/**
 * The founder's catchtype project as #924 reported it: one agent working,
 * one waiting since 16 h ago, twelve imports that read Status unavailable,
 * dated by transcripts from 16 h to 40 days old, and four that ended.
 */
export function createCatchtypeFixture(): CensusModel {
	const row = (
		id: string,
		title: string,
		displayState: "working" | "waiting" | "unknown" | "exited",
		hours: number,
		provider: string,
	): HubProbeSession => ({
		session_id: id,
		session_name: title,
		workspace_id: "catchtype",
		session_class: "managed",
		lifecycle: displayState === "exited" ? "exited" : "ready",
		provider_id: provider,
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: "t",
		capabilities: [],
		ready: displayState !== "exited",
		box_id: "this-laptop",
		box_label: "QA Mac",
		conversation: displayState === "waiting",
		presentation: {
			projectId: "catchtype",
			projectName: "catchtype",
			kind: "agent",
			provider,
			cwd: "/qa/catchtype",
			agentId: `agent-${id}`,
			activityAt: Date.now() - hours * HOUR,
			displayState,
		},
	});
	const sessions = [
		row("ct-lead", "Ship the signing build", "working", 0.05, "claude"),
		row("ct-wait", "Check release notes", "waiting", 16, "codex"),
		...CATCHTYPE_IMPORTS.map((title, index) =>
			row(`ct-import-${index}`, title, "unknown", 16 + index * 80, "claude"),
		),
		...["Fix pasteboard", "Port keyboard layout", "Audit fonts", "Draft store copy"].map(
			(title, index) => row(`ct-ended-${index}`, title, "exited", 30 + index * 12, "codex"),
		),
	];
	return {
		census: [],
		hubs: [{ hubId: "qa", hubLabel: "QA Mac", reachable: true, sessions }],
		failures: [],
		busy: false,
		emptyMessage: "",
		layout: {
			desktop_order: ["catchtype"],
			placements: Object.fromEntries(
				sessions.map((row, order) => [
					row.session_id,
					{ desktop: "catchtype", project: "catchtype", order, branch: "main" },
				]),
			),
		},
		viewOptions: loadHomeViewOptions(),
	};
}

type Presentation = NonNullable<HubProbeSession["presentation"]>;

/** What a hub keeps of a row's presentation with no screen attached, as
 * `kept_presentation` in `crates/dure-app/phone-hub/src/layout.rs` keeps it:
 * no state, time, prompt line or change counts (#1750). */
function keptPresentation({
	pinned,
	projectId,
	projectName,
	cwd,
	kind,
	hostId,
	hostLabel,
	provider,
	notificationsMuted,
	agentId,
	managerAgentId,
	managerSessionId,
}: Presentation): Presentation {
	const kept = {
		pinned,
		projectId,
		projectName,
		cwd,
		kind,
		hostId,
		hostLabel,
		provider,
		notificationsMuted,
		agentId,
		managerAgentId,
		managerSessionId,
	};
	// As on the wire, where the hub leaves an absent field out: a key set to
	// undefined would hide what the phone fills in for it.
	return Object.fromEntries(
		Object.entries(kept).filter(([, value]) => value !== undefined),
	) as Presentation;
}

/** The state words a hub writes itself: only those every phone knows
 * (`row_state.rs`). */
const HUB_STATES: ReadonlySet<string> = new Set([
	"working",
	"waiting",
	"connecting",
	"exited",
	"error",
	"input",
	"blocked",
]);

/** What a hub that reads its agents' Hosts serves on a row no screen holds,
 * as `serve` in `crates/dure-app/phone-hub/src/watched_rows.rs` does (#1246
 * S4): what it keeps, plus the Host's state with the flags beside it, the
 * activity time, the approval the agent waits on and when recovery
 * continues it. Still no prompt line or change counts: only the screen
 * knows those. A row it has no such state for is as it keeps it. */
function hubPresentation(presentation: Presentation): Presentation {
	const kept = keptPresentation(presentation);
	if (!presentation.displayState || !HUB_STATES.has(presentation.displayState)) return kept;
	const {
		displayState,
		signedOut,
		switchingAccount,
		terminalDialog,
		heldPrompts,
		activityAt,
		approval,
		continuesAtMs,
	} = presentation;
	const read = {
		displayState,
		signedOut,
		switchingAccount,
		terminalDialog,
		heldPrompts,
		activityAt,
		approval,
		continuesAtMs,
	};
	return {
		...kept,
		...Object.fromEntries(Object.entries(read).filter(([, value]) => value !== undefined)),
	};
}

/** What the hub serves of rows no screen holds. */
export interface HubServes {
	/** With the screen attached, how many of the last rows it does not seat,
	 * so the hub serves them. Without a screen, the hub serves every row. */
	readonly rows?: number;
	/** The hub reads its agents' Hosts (`live_states.v1`), so it serves their
	 * states. */
	readonly live?: boolean;
	/** Which of the rows the hub serves, by its place among them, has a Host
	 * the hub could not read: it is as the hub keeps it. */
	readonly silent?: number;
}

/**
 * `model` as its phone reads it, at most `agents` rows of it, from a hub
 * whose desktop is attached as its screen or, with `screen` false, not: then
 * each row has only what the hub keeps without one, and with `hub.live`
 * what the hub reads of its Host too. With a screen, `hub.rows` of the last
 * rows are ones it does not seat, served likewise.
 */
export function asServed(
	model: CensusModel,
	screen: boolean,
	agents?: number,
	hub: HubServes = {},
): CensusModel {
	return {
		...model,
		hubs: model.hubs.map((served) => {
			const sessions = served.sessions.slice(0, agents);
			const first = screen ? sessions.length - (hub.rows ?? 0) : 0;
			return {
				...served,
				sessions: sessions.map((row, index) => {
					if (index < first || !row.presentation) return row;
					const presentation =
						hub.live && index - first !== hub.silent
							? hubPresentation(row.presentation)
							: keptPresentation(row.presentation);
					return { ...row, presentation };
				}),
			};
		}),
	};
}

/** Which side of a full Host's own hub's scene home shows (#2247): `on` with
 * the computer and the Host answering, `off` with the computer off, `down`
 * with the Host's hub out of reach and this phone's own SSH server bringing
 * that account's rows, `computer` with the hub out of reach and no such
 * server, so the computer's rows stand in. */
export type HostScenario = "on" | "off" | "down" | "computer";

const HOST_HUB = { hubId: "build", label: "Build box" };

/** The box the computer reaches the Host as. */
const HOST_BOX = "ssh:build";

/** The Host's chat agent with a result, and the turn it is of. */
const HOST_RESULT = { sessionId: "host-1", read: { terminalEpoch: "count-1", turns: 3 } };

/** The tab of the Host's own group (`&desktop=host`). */
export const HOST_TAB = hostGroupId(HOST_HUB);

/** `model`, with a full Host's own hub paired beside its computer: two of the
 * Host's agents the computer's sidebar placed, and two it never placed, which
 * sit in the Host's own group. The computer lists them all too. With
 * `dismissed`, the person dismissed the Host's result by its computer's card;
 * with `renamed`, they renamed the first of them on the computer. */
export function withHost(
	model: CensusModel,
	scenario: HostScenario | null,
	dismissed = false,
	renamed = false,
): CensusModel {
	if (!scenario) return model;
	const result = heldRowKey(HOST_HUB, HOST_RESULT.sessionId);
	const titles = ["Run the nightly build", "Profile the renderer", "Bisect the flaky test", "Update dependencies"];
	const hostSessions: HubProbeSession[] = titles.map((title, index) => ({
		...sessions[index + 20],
		session_id: `host-${index}`,
		session_name: title,
		box_id: "this-laptop",
		box_label: "",
		presentation: {
			...sessions[index + 20].presentation,
			agentId: `host-agent-${index}`,
			displayState: index === 1 ? "waiting" : "working",
			activityAt: Date.now() - (index + 2) * 240_000,
			...(index === 1 ? { read: HOST_RESULT.read } : {}),
		},
		...(index === 1
			? { session_class: "chat_owned", workspace_id: "", terminal_epoch: "", conversation: false, agent_chat: true, mark_read: true }
			: {}),
	}));
	// The computer saw each turn end a little before the Host's hub did.
	const listedByComputer = hostSessions.map((session, index): HubProbeSession => ({
		...session,
		...(renamed && index === 0 ? { session_name: "Nightly build (release 0.3)" } : {}),
		mark_read: false,
		...(session.agent_chat
			? { runs_on: HOST_BOX }
			: { box_id: HOST_BOX, box_label: HOST_HUB.label }),
		presentation: {
			...session.presentation,
			activityAt: (session.presentation?.activityAt ?? 0) - 20_000,
			...(renamed && index === 0 ? { titleGiven: true as const } : {}),
		},
	}));
	const host = {
		hubId: HOST_HUB.hubId,
		hubLabel: HOST_HUB.label,
		reachable: scenario !== "down" && scenario !== "computer",
		sessions: hostSessions,
		account: { user: "dev", host_key_fingerprints: ["SHA256:Nq7kRZQ9bBGrV1xTrDHCkQpn0hd0D2YBm2bVyGMyKdM"] },
	};
	return {
		...model,
		hubs: [
			...model.hubs.map((hub, index) => ({
				...hub,
				reachable: scenario !== "off" && hub.reachable,
				sessions: index === 0 ? [...hub.sessions, ...listedByComputer] : hub.sessions,
			})),
			host,
		],
		census:
			scenario === "down"
				? hostSessions.map((session) => ({
						serverId: "srv-build",
						serverLabel: "dev@build",
						reachable: true,
						session: { ...session, presentation: undefined },
					}))
				: model.census,
		held: {
			hubs: new Map([[HOST_HUB.hubId, HOST_HUB]]),
			servers: new Map([["srv-build", HOST_HUB]]),
			boxes: new Map([[model.hubs[0].hubId, new Map([[HOST_BOX, HOST_HUB]])]]),
		},
		finishedAnswers: {
			...model.finishedAnswers,
			[result]: "Scrolling redraws each row once now; the long list stays at 60 fps.",
		},
		...(dismissed
			? { seenResults: new Map([[dismissedTurnKey(result, HOST_RESULT.read), Date.now()]]) }
			: {}),
		layout: {
			...model.layout,
			placements: {
				...model.layout.placements,
				"host-0": { desktop: "Dure", project: "Dure", order: -2, branch: "main" },
				"host-1": { desktop: "Dure", project: "Dure", order: -1, branch: "main" },
			},
		},
	};
}
