// The desktop's half of the shared table of Host readings (#1246 S4): every
// step is read as this app reads a Host from the wire, and the desktop's own
// rules must show the row and tell the episode the table says. The hub's half
// is `crates/dure-app/phone-hub/src/row_state_tests.rs` and
// `attention_tests.rs`, so the two can never drift apart.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import type { RecoveryLimitReached } from "@/lib/agents/accountRecoveryContract";
import type { AttentionEpisodeKind } from "@/lib/agents/agentAttentionStore";
import {
	type AgentAttentionSource,
	deriveAttentionResolution,
	type EpisodeSighting,
} from "@/lib/agents/agentAttentionWatch";
import type {
	AgentDisplayState,
	AgentTierInputs,
} from "@/lib/agents/agentStateModel";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { hostWaitOf } from "@/lib/agents/inputReason";
import { matchedLimitResetMs } from "@/lib/agents/terminalTurnFailure";
import { presentedDisplayState } from "@/lib/hub/catalogDisplayState";
import { sessionPresentation } from "@/lib/hub/sessionPresentation";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { hostTurnMoved } from "@/lib/sessions/runtime/hostTurnActivity";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import { observedConversationActivity } from "@/lib/agents/chat/observedRuntimeFacts";
import { structuredAgentHmuxState } from "@/lib/agents/structuredAgentRuntime";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import { validateAgentRuntimeState } from "@/lib/terminal/structuredTerminalRecordAdapter";

/** One reading in the Host's own shape (`AgentRuntimeStateProjection`). */
interface HostReading {
	readonly terminal_epoch: string;
	readonly revision: string;
	readonly observed_through_output_seq: string;
	readonly lifecycle: string;
	readonly activity: string;
	readonly attention: string;
	readonly attention_id?: string;
	readonly source: string;
	readonly turn_completed_count?: string;
	readonly startup_gate?: string;
	readonly turn_failure?: string;
	readonly input_reason?: string;
	readonly background_work?: boolean;
	readonly scheduled_only?: boolean;
	readonly held_prompts?: {
		readonly count: string;
		readonly since_unix_ms: string;
		readonly opened_by_enter?: boolean;
	};
}

interface Shows {
	readonly displayState: string;
	readonly signedOut?: true;
	readonly atLimit?: true;
	readonly switchingAccount?: true;
	readonly terminalDialog?: true;
	readonly heldPrompts?: number;
	readonly limitResetsAtMs?: number;
	readonly dated: boolean;
}

interface Due {
	readonly kind: "approval" | "failure" | "question" | "signIn" | "turnFinished";
	readonly id: string;
}

interface Step {
	readonly reading: HostReading;
	readonly signOutAgeMs?: number;
	/** The time the row is shown at, in a case with `limitReached`. */
	readonly nowMs?: number;
	readonly faultAgeMs?: number;
	readonly due?: Due | null;
	readonly shows: Shows;
}

/** One committed row of a chat agent's timeline, as the table holds it. */
interface TimelineMark {
	readonly type: string;
	readonly role?: string;
	readonly state?: string;
	readonly createdAtMs: number;
}

interface ChatStep {
	readonly activity: Omit<DureAgentActivityV1, "agentId">;
	readonly rows: readonly TimelineMark[];
	readonly shows: { readonly displayState: string; readonly activityAt: number | null };
}

interface ChatCase {
	readonly name: string;
	readonly steps: readonly ChatStep[];
}

interface Case {
	readonly name: string;
	readonly desktopDiffers?: string;
	readonly signOutMove?: NonNullable<AgentTierInputs["signedOutSwitch"]>;
	readonly limitReached?: Omit<RecoveryLimitReached, "agentId">;
	readonly fault?: {
		readonly waits: boolean;
		readonly over?: { readonly terminalEpoch: string; readonly attentionId: string; readonly wentOn: boolean };
	};
	readonly steps: readonly Step[];
}

const table = JSON.parse(
	readFileSync(
		new URL(
			"../../../crates/dure-app/phone-hub/testdata/host-readings-v1.json",
			import.meta.url,
		),
		"utf8",
	),
) as {
	readonly hostReadingsVersion: number;
	readonly cases: readonly Case[];
	readonly chatCases: readonly ChatCase[];
};

/** A Host reading as this app's wire delivers it
 * (`src-tauri/src/hmux/wire/observer.rs`), then as this app reads it: the
 * validator leaves out a reason this app does not know. */
function desktopReading(reading: HostReading): HmuxAgentRuntimeState {
	return validateAgentRuntimeState({
		terminalEpoch: reading.terminal_epoch,
		revision: reading.revision,
		observedThroughOutputSeq: reading.observed_through_output_seq,
		lifecycle: reading.lifecycle,
		activity: reading.activity,
		attention: reading.attention,
		attentionId: reading.attention_id ?? null,
		source: reading.source,
		turnCompletedCount: reading.turn_completed_count ?? "0",
		...(reading.held_prompts
			? {
					heldPrompts: {
						count: Number(reading.held_prompts.count),
						sinceUnixMs: Number(reading.held_prompts.since_unix_ms),
						openedByEnter: reading.held_prompts.opened_by_enter,
						senders: [],
					},
				}
			: {}),
		...(reading.startup_gate ? { startupGate: reading.startup_gate } : {}),
		...(reading.turn_failure ? { turnFailure: reading.turn_failure } : {}),
		...(reading.input_reason ? { inputReason: reading.input_reason } : {}),
		// The wire leaves both out while false.
		...(reading.background_work ? { backgroundWork: true } : {}),
		...(reading.scheduled_only ? { scheduledOnly: true } : {}),
	});
}

const DUE_KIND: Readonly<Record<AttentionEpisodeKind, Due["kind"]>> = {
	approval: "approval",
	failure: "failure",
	input: "question",
	signIn: "signIn",
	done: "turnFinished",
};

/** What recovery says of a passing fault, as this window keeps it. */
function faultTiers({ waits, over }: NonNullable<Case["fault"]>): Partial<AgentTierInputs> {
	return {
		faultOver: over
			? { terminalEpoch: over.terminalEpoch, attentionId: over.attentionId, outcome: over.wentOn ? "went_on" : "lasts" }
			: null,
		...(waits ? { continuesAtMs: START_MS } : {}),
	};
}

/** When the replay of a case starts, in the watcher's clock. */
const START_MS = 1_000_000;

/** One case through the desktop's attention watcher, round by round, as it
 * runs: what each row publishes and which episodes it tells. The watcher's
 * clock stands at each step's sign-out or fault age, so it measures the age itself. */
function replay(item: Case): { readonly shows: Shows; readonly told: Due[] }[] {
	let previous = new Map<string, AgentDisplayState>();
	let approvalSignatures = new Map<string, string>();
	let turnCompletedCounts = new Map<string, string>();
	let waitingSince = new Map<string, number>();
	let episodesSeen = new Map<string, EpisodeSighting>();
	let before: HmuxAgentRuntimeState | undefined;
	return item.steps.map((step, index) => {
		const hmux = desktopReading(step.reading);
		const tiers: AgentTierInputs = {
			hmux,
			hmuxObserved: true,
			...(item.signOutMove ? { signedOutSwitch: item.signOutMove } : {}),
			...(item.fault ? faultTiers(item.fault) : {}),
		};
		const source: AgentAttentionSource = {
			agentId: "agent-1",
			sessionId: "session-1",
			seatKey: "seat-1",
			tiers,
		};
		const resolved = deriveAttentionResolution(
			previous,
			[source],
			{},
			{
				approvalSignatures,
				turnCompletedCounts,
				waitingSince,
				episodesSeen,
				nowMs: START_MS + (step.signOutAgeMs ?? step.faultAgeMs ?? index),
			},
		);
		// What the screen publishes for the row (`useHubSidebarLayout.ts`).
		const presentation = sessionPresentation({
			displayState: resolved.displayStates["agent-1"],
			switchingAccount: resolved.switchingAccount["agent-1"],
			hostWait: hostWaitOf(hmux),
			limitResetsAtMs: matchedLimitResetMs(resolved.displayStates["agent-1"], hmux, item.limitReached, step.nowMs ?? 0),
		});
		const shows: Shows = {
			displayState: presentation.displayState ?? "",
			...(presentation.signedOut ? { signedOut: true as const } : {}),
			...(presentation.atLimit ? { atLimit: true as const } : {}),
			...(presentation.switchingAccount
				? { switchingAccount: true as const }
				: {}),
			...(presentation.terminalDialog ? { terminalDialog: true as const } : {}),
			...(presentation.heldPrompts === undefined
				? {}
				: { heldPrompts: presentation.heldPrompts }),
			...(presentation.limitResetsAtMs === undefined
				? {}
				: { limitResetsAtMs: presentation.limitResetsAtMs }),
			dated: hostTurnMoved(before, hmux),
		};
		const prefix = `hmux:seat-1:${hmux.terminalEpoch}:`;
		const told = resolved.bumps.map((bump) => ({
			kind: DUE_KIND[bump.kind],
			id: bump.eventId?.startsWith(prefix)
				? bump.eventId.slice(prefix.length)
				: String(bump.eventId),
		}));
		previous = new Map(Object.entries(resolved.displayStates));
		approvalSignatures = resolved.approvalSignatures;
		turnCompletedCounts = resolved.turnCompletedCounts;
		waitingSince = resolved.waitingSince;
		episodesSeen = resolved.episodesSeen;
		before = hmux;
		return { shows, told };
	});
}

const dueOf = (step: Step): Due[] => (step.due ? [step.due] : []);

describe("the shared table of Host readings", () => {
	it("is the version both sides read", () => {
		expect(table.hostReadingsVersion).toBe(1);
		expect(table.cases.length).toBeGreaterThanOrEqual(23);
	});

	it.each(table.cases.map((item) => [item.name, item] as const))(
		"%s: the row shows what the table says",
		(_name, item) => {
			const rounds = replay(item);
			item.steps.forEach((step, index) => {
				expect(rounds[index]?.shows, `step ${index}`).toEqual(step.shows);
			});
		},
	);

	// The catalog writes only words a phone's status mark draws, with a
	// sign-out as `input` and its flag, which a phone reads back as the
	// sign-out.
	it("shows only words a phone draws", () => {
		for (const item of table.cases) {
			for (const step of item.steps) {
				const word = step.shows.displayState as AgentDisplayState;
				expect(Object.keys(AGENT_STATUS_MARK)).toContain(word);
				expect(["signedOut", "limit", "unknown"]).not.toContain(word);
				expect(
					presentedDisplayState({
						displayState: word as Exclude<
							AgentDisplayState,
							"signedOut" | "limit"
						>,
						...(step.shows.signedOut ? { signedOut: true } : {}),
						...(step.shows.atLimit ? { atLimit: true } : {}),
					}),
				).toBe(
					step.shows.signedOut
						? "signedOut"
						: step.shows.atLimit
							? "limit"
							: word,
				);
			}
		}
	});

	// The desktop's notifier tells the episode the table's `due` says. A case
	// of what recovery does pins only what the row shows.
	it.each(
		table.cases
			.filter((item) => !item.desktopDiffers && !item.signOutMove && !item.fault)
			.map((item) => [item.name, item] as const),
	)("%s: the desktop tells what is due", (_name, item) => {
		const rounds = replay(item);
		item.steps.forEach((step, index) => {
			expect(rounds[index]?.told, `step ${index}`).toEqual(dueOf(step));
		});
	});

	// Where the table says the desktop tells something else, it still does,
	// so a stale exemption cannot hide a change.
	it.each(
		table.cases
			.filter((item) => item.desktopDiffers)
			.map((item) => [item.name, item] as const),
	)("%s: the desktop still differs", (_name, item) => {
		const rounds = replay(item);
		expect(
			item.steps.some(
				(step, index) =>
					JSON.stringify(rounds[index]?.told) !== JSON.stringify(dueOf(step)),
			),
		).toBe(true);
	});
});

/** A chat agent's timeline page as its conversation holds it on the
 * desktop: these committed rows, with nothing still streaming and no request
 * open, which only the desktop counts. */
function chatPage(rows: readonly TimelineMark[]): AgentTimelinePageV1 {
	return {
		rows: rows.map((row, index) => ({
			sequence: String(index + 1),
			item: {
				itemId: `item-${index + 1}`,
				createdAtMs: row.createdAtMs,
				body:
					row.type === "message"
						? { type: "message", role: row.role ?? "user", markdown: "" }
						: row.type === "lifecycle"
							? { type: "lifecycle", state: row.state ?? "" }
							: { type: row.type },
			},
		})),
		liveText: [],
		pendingRequests: [],
	} as unknown as AgentTimelinePageV1;
}

describe("the shared table's chat agents", () => {
	// A chat agent has no Host: the desktop reads the feed's activity as one
	// (`structuredAgentHmuxState`) through the same watcher, and dates its row
	// by its timeline (`observedConversationActivity`). The hub's half is
	// `row_state_tests.rs`.
	it.each(table.chatCases.map((item) => [item.name, item] as const))(
		"%s: the desktop shows what the table says",
		(_name, item) => {
			let previous = new Map<string, AgentDisplayState>();
			item.steps.forEach((step, index) => {
				const activity: DureAgentActivityV1 = { agentId: "agent-1", ...step.activity };
				const resolved = deriveAttentionResolution(
					previous,
					[
						{
							agentId: "agent-1",
							sessionId: "session-1",
							seatKey: "seat-1",
							tiers: { hmux: structuredAgentHmuxState(activity), hmuxObserved: true },
						},
					],
					{},
					{ nowMs: START_MS + index },
				);
				previous = new Map(Object.entries(resolved.displayStates));
				const presentation = sessionPresentation({
					displayState: resolved.displayStates["agent-1"],
				});
				expect(
					{
						displayState: presentation.displayState ?? "",
						activityAt: observedConversationActivity(chatPage(step.rows)).at ?? null,
					},
					`step ${index}`,
				).toEqual(step.shows);
			});
		},
	);
});
