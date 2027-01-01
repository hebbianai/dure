import { describe, expect, it } from "vitest";
import { presentAgentRuntimeRepair } from "@/lib/agents/agentRuntimeRepair";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	parseStructuredAgentPaneCommand,
	parseStructuredAgentPaneCommandOutcome,
	parseStructuredAgentPanePresentation,
	STRUCTURED_AGENT_PANE_UNAVAILABLE,
	type StructuredAgentPanePresentationV1,
	structuredAgentPaneMoves,
} from "@/lib/agents/chat/structuredAgentPaneSurface";

const presentation: StructuredAgentPanePresentationV1 = {
	schemaVersion: 1,
	inputLocked: false,
	accountMovesLocked: false,
	accountBusy: false,
	accountFailure: "Usage limit reached",
	runtimeSwitchLocked: false,
	runtimeSwitchBusy: false,
	newConversation: true,
	conversationFailure: null,
	recovery: {
		switchAccountTarget: "Work",
		signIn: "Sign in to Personal on build-box again…",
		signInDirectory: "claude-personal",
		answered: true,
		limit: { model: "Opus", resetsAtMs: 1_800_000_000_000 },
		continuesAtMs: 1_800_000_000_000,
		continuesOn: "codex",
		held: { reason: "other_organization", account: "Personal" },
		moves: [
			{
				failureItemId: "failure-1",
				from: { account: "Personal", organization: "Example Co" },
				to: { account: "Work", organization: null },
				sharedOrganization: null,
			},
		],
		goOnWith: { provider: "codex", account: "Spare", moving: true },
		goOnWithModel: { name: "Gemini 4 Neon", moving: false, failed: "The model didn't change." },
		moveFailure: {
			provider: "codex",
			reason: "Work moves to another provider only between personal logins.",
			failed: true,
		},
	},
	runtimeRepair: {
		change: "account",
		cause: "sign_in",
		check: null,
		account: "Work",
		previousAccount: "Home",
		steps: ["resume"],
		resuming: false,
		resumeFailed: true,
		resumeReason: "The backend did not answer.",
		details:
			"change: account\nfailure: credential_unavailable (codex_app_server_credential_unavailable)\noperation: switch-1",
	},
};

describe("structured Agent pane presentation", () => {
	it("mirrors a held wake without authorizing a second Resume", () => {
		const conversationHolder = { agentId: "agent-2", name: "Release notes" };
		const runtimeRepair = presentAgentRuntimeRepair({
			operationId: "wake-1",
			routeAuthority: testDureBackendRouteAuthority("local", "generation-1"),
			conversationHolderSessionId: "session-held",
			conversationHolder,
		}, { steps: ["resume"], resuming: true });
		const mirror = parseStructuredAgentPanePresentation({ ...presentation, runtimeRepair });
		expect(mirror?.runtimeRepair).toMatchObject({
			conversationHolderSessionId: "session-held",
			conversationHolder,
			steps: [],
			resuming: false,
		});
		expect(parseStructuredAgentPanePresentation({
			...presentation, runtimeRepair: { ...runtimeRepair, steps: ["resume"] },
		})).toBeUndefined();
		expect(parseStructuredAgentPanePresentation({
			...presentation, runtimeRepair: { ...runtimeRepair, supersededBy: conversationHolder },
		})).toBeUndefined();
		const continued = presentAgentRuntimeRepair({
			operationId: "stop-1",
			routeAuthority: testDureBackendRouteAuthority("local", "generation-1"),
			supersededBy: conversationHolder,
		}, { steps: [], resuming: false });
		expect(parseStructuredAgentPanePresentation({
			...presentation, runtimeRepair: continued,
		})?.runtimeRepair).toEqual(continued);
		for (const kind of ["open_conversation_holder", "remove_superseded_agent"]) {
			const command = { kind, holderId: conversationHolder.agentId };
			expect(parseStructuredAgentPaneCommand(command)).toEqual(command);
			expect(parseStructuredAgentPaneCommand({ kind })).toBeUndefined();
		}
	});

	it("survives the trip to a large window unchanged", () => {
		const transferred = JSON.parse(JSON.stringify(presentation));
		expect(parseStructuredAgentPanePresentation(transferred)).toEqual(
			presentation,
		);
		expect(
			parseStructuredAgentPanePresentation(STRUCTURED_AGENT_PANE_UNAVAILABLE),
		).toEqual(STRUCTURED_AGENT_PANE_UNAVAILABLE);
		const resuming = {
			...presentation,
			runtimeRepair: {
				...presentation.runtimeRepair!,
				change: null,
				cause: null,
				steps: ["sign_in", "choose_account"] as const,
				resuming: true,
			},
		};
		expect(
			parseStructuredAgentPanePresentation(JSON.parse(JSON.stringify(resuming))),
		).toEqual(resuming);
		// The check of the account's folder behind its cause crosses too (#2662).
		const checked = {
			...presentation,
			runtimeRepair: {
				...presentation.runtimeRepair!,
				check: "credential_overlay_unwritable",
			},
		};
		expect(
			parseStructuredAgentPanePresentation(JSON.parse(JSON.stringify(checked))),
		).toEqual(checked);
		// The account an admitted switch waits for crosses too, the default
		// account as null (#2662).
		for (const waitingAccountId of ["work", null]) {
			const waiting = { ...presentation, waitingAccountId };
			expect(
				parseStructuredAgentPanePresentation(JSON.parse(JSON.stringify(waiting))),
			).toEqual(waiting);
		}
		// And whether the account the agent runs on ends that switch (#3836).
		for (const waitingKeepsCurrent of [true, false]) {
			const keeps = {
				...presentation,
				waitingAccountId: "work",
				waitingKeepsCurrent,
			};
			expect(
				parseStructuredAgentPanePresentation(JSON.parse(JSON.stringify(keeps))),
			).toEqual(keeps);
		}
		// And the account a failed switch was moving to, which the switcher
		// offers to sign in (#2662), plus any occupied-folder alternative (#3530).
		for (const failedAccountId of ["work", null]) {
			const failed = {
				...presentation,
				failedAccountId,
				failedAlternativeAccountId: "spare",
			};
			expect(
				parseStructuredAgentPanePresentation(
					JSON.parse(JSON.stringify(failed)),
				),
			).toEqual(failed);
		}
	});

	it("refuses a presentation it cannot trust", () => {
		for (const candidate of [
			null,
			{ ...presentation, schemaVersion: 2 },
			{ ...presentation, inputLocked: "no" },
			{ ...presentation, accountFailure: "x".repeat(4_097) },
			{ ...presentation, accountFailure: 7 },
			{ ...presentation, recovery: { ...presentation.recovery, signIn: 1 } },
			{
				...presentation,
				recovery: { ...presentation.recovery, signInDirectory: 1 },
			},
			{
				...presentation,
				recovery: { ...presentation.recovery, continuesAtMs: -1 },
			},
			{
				...presentation,
				recovery: { ...presentation.recovery, continuesOn: "nobody" },
			},
			{
				...presentation,
				recovery: {
					...presentation.recovery,
					answered: "yes",
				},
			},
			{
				...presentation,
				recovery: { ...presentation.recovery, limit: { model: "" } },
			},
			{
				...presentation,
				recovery: {
					...presentation.recovery,
					held: { reason: "moved", account: "Personal" },
				},
			},
			{
				...presentation,
				recovery: { ...presentation.recovery, moves: undefined },
			},
			{
				...presentation,
				recovery: {
					...presentation.recovery,
					goOnWith: { provider: "a-later-provider", moving: false },
				},
			},
			{
				...presentation,
				recovery: { ...presentation.recovery, goOnWith: "codex" },
			},
			{
				...presentation,
				recovery: { ...presentation.recovery, goOnWith: { provider: "codex", account: "", moving: false } },
			},
			{
				...presentation,
				recovery: { ...presentation.recovery, goOnWithModel: { name: "Gemini 4 Neon" } },
			},
			{
				...presentation,
				recovery: {
					...presentation.recovery,
					moveFailure: { provider: "codex", reason: "", failed: true },
				},
			},
			{
				...presentation,
				recovery: {
					...presentation.recovery,
					moveFailure: { provider: "codex", reason: "Under way." },
				},
			},
			{
				...presentation,
				recovery: {
					...presentation.recovery,
					moves: [{ failureItemId: "", from: {}, to: {} }],
				},
			},
			{ ...presentation, runtimeRepair: undefined },
			{
				...presentation,
				runtimeRepair: { ...presentation.runtimeRepair, change: "model" },
			},
			{
				...presentation,
				runtimeRepair: { ...presentation.runtimeRepair, steps: ["retry"] },
			},
			{
				...presentation,
				runtimeRepair: { ...presentation.runtimeRepair, resuming: "no" },
			},
			{
				...presentation,
				runtimeRepair: { ...presentation.runtimeRepair, resumeReason: 7 },
			},
			{
				...presentation,
				runtimeRepair: {
					...presentation.runtimeRepair,
					details: "x".repeat(4_097),
				},
			},
			{
				...presentation,
				runtimeRepair: { ...presentation.runtimeRepair, operationId: "x" },
			},
			// Only a check the app words, which has no other text to mirror.
			{
				...presentation,
				runtimeRepair: {
					...presentation.runtimeRepair,
					check: "credential_overlay_new_check",
				},
			},
			// An account's name is bounded text, or none (#2662).
			{
				...presentation,
				runtimeRepair: { ...presentation.runtimeRepair, account: 7 },
			},
			{
				...presentation,
				runtimeRepair: {
					...presentation.runtimeRepair,
					previousAccount: "x".repeat(100_000),
				},
			},
			{ ...presentation, waitingAccountId: 7 },
			{ ...presentation, waitingKeepsCurrent: "yes" },
			{ ...presentation, failedAccountId: 7 },
		]) {
			expect(parseStructuredAgentPanePresentation(candidate)).toBeUndefined();
		}
	});
});

describe("a Chat's account moves", () => {
	const side = (
		name: string,
		organization: { id: string; name?: string } | null,
	) => ({
		name,
		organization,
	});
	it("names a shared organization once, by its id", () => {
		const team = { id: "org-team", name: "Example Team" };
		expect(
			structuredAgentPaneMoves([
				{
					attemptId: "a",
					failureItemId: "f1",
					from: side("Work", team),
					to: side("Backup", team),
				},
				// Two organizations that share a name are still two: both named.
				{
					attemptId: "b",
					failureItemId: "f2",
					from: side("Work", team),
					to: side("Other", { id: "org-other", name: "Example Team" }),
				},
				// An unknown side shares nothing.
				{
					attemptId: "c",
					failureItemId: "f3",
					from: side("Work", team),
					to: side("Spare", null),
				},
				// A terminal Agent's move answers no Chat item.
				{ attemptId: "d", from: side("Work", team), to: side("Backup", team) },
				// No name: the id names it.
				{
					attemptId: "e",
					failureItemId: "f4",
					from: side("Plus", { id: "workspace-1" }),
					to: side("Plus 2", { id: "workspace-1" }),
				},
			]),
		).toEqual([
			{
				failureItemId: "f1",
				from: { account: "Work", organization: "Example Team" },
				to: { account: "Backup", organization: "Example Team" },
				sharedOrganization: "Example Team",
			},
			{
				failureItemId: "f2",
				from: { account: "Work", organization: "Example Team" },
				to: { account: "Other", organization: "Example Team" },
				sharedOrganization: null,
			},
			{
				failureItemId: "f3",
				from: { account: "Work", organization: "Example Team" },
				to: { account: "Spare", organization: null },
				sharedOrganization: null,
			},
			{
				failureItemId: "f4",
				from: { account: "Plus", organization: "workspace-1" },
				to: { account: "Plus 2", organization: "workspace-1" },
				sharedOrganization: "workspace-1",
			},
		]);
	});
});

describe("structured Agent pane commands", () => {
	it("accepts exactly the commands the pane runs", () => {
		for (const command of [
			{ kind: "switch_account", accountId: null },
			{ kind: "switch_account", accountId: "account-2" },
			{ kind: "switch_to_terminal", sourceStopPolicy: "preserve" },
			{
				kind: "switch_to_terminal",
				sourceStopPolicy: "discard",
				expectedSourceRevision: 7,
			},
			{ kind: "new_conversation" },
			{ kind: "dismiss_conversation_failure" },
			{ kind: "recovery_switch_account" },
			{ kind: "recovery_move_provider" },
			{ kind: "recovery_go_on_with_model" },
			{ kind: "sign_in" },
			{ kind: "signed_in" },
			{ kind: "resume_runtime_repair" },
		]) {
			expect(parseStructuredAgentPaneCommand(command)).toEqual(command);
		}
	});

	it("drops anything else, including extra fields", () => {
		for (const command of [
			undefined,
			{ kind: "delete_agent" },
			{ kind: "new_conversation", target: "fresh" },
			{ kind: "resume_runtime_repair", operationId: "switch-1" },
			{ kind: "switch_account" },
			{ kind: "remote_login", accountId: "account-2" },
			{ kind: "copy_to_host", accountId: "account-2" },
			{ kind: "switch_to_terminal", sourceStopPolicy: "force" },
			{
				kind: "switch_to_terminal",
				sourceStopPolicy: "discard",
				expectedSourceRevision: 1.5,
			},
		]) {
			expect(parseStructuredAgentPaneCommand(command)).toBeUndefined();
		}
	});

	it("accepts only a well-formed refused-switch outcome", () => {
		const outcome = {
			kind: "runtime_transition_refused",
			refusal: {
				code: "agent_runtime_source_busy",
				message: "busy",
				sourceActive: { expectedSourceRevision: 3 },
			},
		};
		expect(parseStructuredAgentPaneCommandOutcome(outcome)).toEqual(outcome);
		expect(
			parseStructuredAgentPaneCommandOutcome({ ...outcome, extra: true }),
		).toBeUndefined();
		expect(
			parseStructuredAgentPaneCommandOutcome({
				kind: "runtime_transition_refused",
				refusal: { message: "busy" },
			}),
		).toBeUndefined();
	});
});
