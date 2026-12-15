// The desktop's half of the shared table of Host readings (#1246 S4): every
// step is read as this app reads a Host from the wire, and the desktop's own
// rules must show the row and tell the episode the table says. The hub's half
// is `crates/dure-app/phone-hub/src/row_state_tests.rs` and
// `attention_tests.rs`, so the two can never drift apart.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import type { AttentionEpisodeKind } from "@/lib/agents/agentAttentionStore";
import {
	type AgentAttentionSource,
	deriveAttentionResolution,
	type SignOutSighting,
} from "@/lib/agents/agentAttentionWatch";
import {
	type AgentDisplayState,
	type AgentTierInputs,
	resolveAgentState,
	signOutRecovery,
} from "@/lib/agents/agentStateModel";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { hostWaitOf } from "@/lib/agents/inputReason";
import { presentedDisplayState } from "@/lib/hub/catalogDisplayState";
import { sessionPresentation } from "@/lib/hub/sessionPresentation";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { hostTurnMoved } from "@/lib/sessions/runtime/hostTurnActivity";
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
	readonly input_reason?: string;
	readonly held_prompts?: {
		readonly count: string;
		readonly since_unix_ms: string;
	};
}

interface Shows {
	readonly displayState: string;
	readonly signedOut?: true;
	readonly switchingAccount?: true;
	readonly terminalDialog?: true;
	readonly heldPrompts?: number;
	readonly dated: boolean;
}

interface Due {
	readonly kind: "approval" | "question" | "signIn" | "turnFinished";
	readonly id: string;
}

interface Step {
	readonly reading: HostReading;
	readonly signOutAgeMs?: number;
	readonly due?: Due | null;
	readonly shows: Shows;
}

interface Case {
	readonly name: string;
	readonly desktopDiffers?: string;
	readonly signOutMove?: NonNullable<AgentTierInputs["signedOutSwitch"]>;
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
) as { readonly hostReadingsVersion: number; readonly cases: readonly Case[] };

/** The Host input reasons this app knows; the wire leaves out the rest. */
const KNOWN_REASONS = new Set(["terminal_dialog", "held_prompts"]);

/** A Host reading as this app's wire delivers it
 * (`src-tauri/src/hmux/wire/observer.rs`), then as this app reads it. */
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
						senders: [],
					},
				}
			: {}),
		...(reading.startup_gate ? { startupGate: reading.startup_gate } : {}),
		...(reading.input_reason && KNOWN_REASONS.has(reading.input_reason)
			? { inputReason: reading.input_reason }
			: {}),
	});
}

function tiersOf(
	hmux: HmuxAgentRuntimeState,
	item: Case,
	step: Step,
): AgentTierInputs {
	return {
		hmux,
		hmuxObserved: true,
		...(item.signOutMove ? { signedOutSwitch: item.signOutMove } : {}),
		...(step.signOutAgeMs === undefined
			? {}
			: { signOutAgeMs: step.signOutAgeMs }),
	};
}

/** What the desktop's screen publishes for the row, as the catalog spells
 * it, beside whether a turn moved since the reading before. */
function shownBy(
	tiers: AgentTierInputs,
	hmux: HmuxAgentRuntimeState,
	before: HmuxAgentRuntimeState | undefined,
): Shows {
	const state = resolveAgentState(tiers);
	const presentation = sessionPresentation({
		displayState: state,
		switchingAccount:
			state === "connecting" && signOutRecovery(tiers) !== undefined,
		hostWait: hostWaitOf(hmux),
	});
	return {
		displayState: presentation.displayState ?? "",
		...(presentation.signedOut ? { signedOut: true as const } : {}),
		...(presentation.switchingAccount
			? { switchingAccount: true as const }
			: {}),
		...(presentation.terminalDialog ? { terminalDialog: true as const } : {}),
		...(presentation.heldPrompts === undefined
			? {}
			: { heldPrompts: presentation.heldPrompts }),
		dated: hostTurnMoved(before, hmux),
	};
}

const DUE_KIND: Readonly<Record<AttentionEpisodeKind, Due["kind"]>> = {
	approval: "approval",
	input: "question",
	signIn: "signIn",
	done: "turnFinished",
};

describe("the shared table of Host readings", () => {
	it("is the version both sides read", () => {
		expect(table.hostReadingsVersion).toBe(1);
		expect(table.cases.length).toBeGreaterThanOrEqual(23);
	});

	it.each(table.cases.map((item) => [item.name, item] as const))(
		"%s: the row shows what the table says",
		(_name, item) => {
			let before: HmuxAgentRuntimeState | undefined;
			for (const step of item.steps) {
				const hmux = desktopReading(step.reading);
				expect(shownBy(tiersOf(hmux, item, step), hmux, before)).toEqual(
					step.shows,
				);
				before = hmux;
			}
		},
	);

	// Each state word a step shows is one every phone draws, and reads back
	// as the state the desktop resolved.
	it("shows only words a phone knows", () => {
		for (const item of table.cases) {
			for (const step of item.steps) {
				const word = step.shows.displayState as AgentDisplayState;
				expect(Object.keys(AGENT_STATUS_MARK)).toContain(word);
				expect(word).not.toBe("signedOut");
				expect(word).not.toBe("unknown");
				expect(
					presentedDisplayState({
						displayState: word as Exclude<AgentDisplayState, "signedOut">,
						...(step.shows.signedOut ? { signedOut: true } : {}),
					}),
				).toBe(step.shows.signedOut ? "signedOut" : word);
			}
		}
	});

	// The desktop's notifier tells the episode the table's `due` says, except
	// where `desktopDiffers` says why it tells something else. A case of
	// recovery's move pins only what the row shows.
	it.each(
		table.cases
			.filter((item) => !item.desktopDiffers && !item.signOutMove)
			.map((item) => [item.name, item] as const),
	)("%s: the desktop tells what is due", (_name, item) => {
		let previous = new Map<string, AgentDisplayState>();
		let approvalSignatures = new Map<string, string>();
		let turnCompletedCounts = new Map<string, string>();
		let waitingSince = new Map<string, number>();
		let signOutsSeen = new Map<string, SignOutSighting>();
		item.steps.forEach((step, index) => {
			const hmux = desktopReading(step.reading);
			const source: AgentAttentionSource = {
				agentId: "agent-1",
				sessionId: "session-1",
				seatKey: "seat-1",
				tiers: tiersOf(hmux, item, step),
			};
			const resolved = deriveAttentionResolution(
				previous,
				[source],
				{},
				{
					approvalSignatures,
					turnCompletedCounts,
					waitingSince,
					signOutsSeen,
					nowMs: 1_000 * (index + 1),
				},
			);
			const prefix = `hmux:seat-1:${hmux.terminalEpoch}:`;
			const told = resolved.bumps.map((bump) => ({
				kind: DUE_KIND[bump.kind],
				id: bump.eventId?.startsWith(prefix)
					? bump.eventId.slice(prefix.length)
					: bump.eventId,
			}));
			expect(told, `step ${index}`).toEqual(step.due ? [step.due] : []);
			previous = new Map(Object.entries(resolved.displayStates));
			approvalSignatures = resolved.approvalSignatures;
			turnCompletedCounts = resolved.turnCompletedCounts;
			waitingSince = resolved.waitingSince;
			signOutsSeen = resolved.signOutsSeen;
		});
	});
});
