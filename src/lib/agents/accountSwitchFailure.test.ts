import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	AccountSwitchFailure,
	accountSwitchFailure,
	accountSwitchFailureSentence,
	isMoveAtLimit,
	isParkedSwitch,
	isSharingNotAgreed,
	isSwitchReplaceable,
	isSwitchUnconfirmed,
	isSwitchUnderWay,
	occupiedFolderAlternative,
	occupiedFolderConflictOffer,
	sharingNotAgreed,
	sharingUnsupported,
	switchFailurePasses,
	switchMayWorkAgain,
	providerMoveFailure,
} from "@/lib/agents/accountSwitchFailure";
import {
	AgentSessionWindowCommandError,
	agentSessionWindowCommandRefusal,
} from "@/lib/workspace/window/agentSessionWindowCommandRefusal";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { listOf, t } from "@/lib/i18n";
import {
	DureAgentRuntimeChangeInProgress,
	DureAgentRuntimeChangeRefusal,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { formatBytes } from "@/lib/usage/systemResources";
import type { Project } from "@/types";

const refused = (code: string, details?: Record<string, unknown>) =>
	new DureBackendRequestError(
		code,
		"the backend's own English sentence",
		{ kind: "operation", disposition: "terminal" },
		details,
	);
const agent = agentFixture({
	id: "agent-agy",
	provider: "antigravity",
	projectId: "project-1",
	conversationId: "conversation-1",
	runtimeBinding: { ...managedBindingFixture(), credentialId: "home" },
});

it("tells a reason that may pass by itself from an account that can't be used (#4493)", () => {
	const retry = (code: string, message = code) =>
		new DureBackendRequestError(code, message, { kind: "operation", disposition: "retry_same" });
	const signedOut = new AccountSwitchFailure("account_switch_target_signed_out", "Spare is signed out.", retry("agent_runtime_source_retained"));
	const folder = retry(
		"provider_credential_profile_unavailable",
		"credential_overlay_wrong_type: the account folder has its own skills where Dure links the shared ones from the provider's home; move them out of the folder and try again",
	);
	for (const passing of [
		retry("backend_busy"),
		new DureBackendRequestError("backend_transport_timeout", "no answer", { kind: "transport" }),
		new DureAgentRuntimeSourceActiveError(retry("agent_runtime_source_busy")),
	]) {
		expect(switchFailurePasses(passing), passing.message).toBe(true);
		expect(switchMayWorkAgain(passing), passing.message).toBe(true);
	}
	// The person can fix these, but waiting doesn't.
	for (const account of [signedOut, folder]) {
		expect(switchFailurePasses(account), account.message).toBe(false);
		expect(switchMayWorkAgain(account), account.message).toBe(true);
	}
	for (const final of [refused("account_refused"), new Error("credential_reference_unavailable"), new AccountSwitchFailure("account_switch_under_way", "It finishes by itself.", retry("x"))]) {
		expect(switchFailurePasses(final), final.message).toBe(false);
		expect(switchMayWorkAgain(final), final.message).toBe(false);
	}
});

describe("why an account switch did not happen (#2046)", () => {
	const inspect = vi.fn();
	const word = async (error: unknown) =>
		accountSwitchFailure(
			agent.id,
			"work",
			error,
			(() => ({ inspect })) as never,
		);
	const sentence = async (error: unknown) =>
		accountSwitchFailureSentence(await word(error));
	const unchanged = (reason: string) =>
		t("agents.accountSwitch.unchanged", { reason });
	const stopped = (reason: string) =>
		t("agents.accountSwitch.stopped", { reason });
	// Parked on the account the switch was to, as the backend reads it.
	const target = {
		kind: "credential_reference",
		reference_id: "work",
		credential_generation: "generation-1",
	} as const;
	const parked = (providerCode: string, failureKind = "runtime_unavailable") =>
		inspect.mockResolvedValue({
			state: "repair_required",
			operationId: "operation-1",
			failureKind,
			providerCode,
			targetExecutionProfile: target,
		});

	beforeEach(() => {
		inspect.mockReset().mockResolvedValue({ state: "stable" });
		useStore.setState({
			agents: [
				agent,
				agentFixture({
					id: "agent-other",
					displayName: "release-notes",
					provider: "antigravity",
					conversationId: "conversation-2",
				}),
			],
			accounts: [
				{ id: "work", provider: "antigravity", name: "Work", dir: "/a/work" },
			],
			projects: [
				{ id: "project-1", path: "/work/app", kind: "local" } as Project,
			],
		});
	});

	it("inspects a parked switch only on the requested backend", async () => {
		const other = { ...agent, runtimeBinding: managedBindingFixture({ backendProfileId: "other" }) };
		useStore.setState({ agents: [other, agent] });
		const client = vi.fn(() => ({ inspect }));
		inspect.mockResolvedValueOnce({ state: "stable" });
		await accountSwitchFailure(agent.id, "work", refused("agent_runtime_repair_required"), client as never, "local");
		expect(client).toHaveBeenCalledExactlyOnceWith({ profileId: "local" });
	});

	it("does not name the other backend's agent in a conversation conflict", async () => {
		const other = { ...agent, conversationId: "elsewhere", runtimeBinding: managedBindingFixture({ backendProfileId: "other" }) };
		useStore.setState({ agents: [agent, other] });
		const failure = await accountSwitchFailure(agent.id, "work", refused("account_conversations_conflict", { conversationId: "elsewhere" }),
			(() => ({ inspect })) as never, "local");
		expect(accountSwitchFailureSentence(failure)).toBe(unchanged(t("agents.accountSharing.failed.conflictOther", { account: "Work" })));
	});

	it("says in its own sentence how much room is needed and how much is free", async () => {
		const numbers = { neededBytes: 3_400_000_000, freeBytes: 1_200_000_000 };
		expect(
			await sentence(refused("account_conversations_no_space", numbers)),
		).toBe(
			unchanged(
				t("agents.accountSharing.failed.noSpace", {
					needed: formatBytes(numbers.neededBytes),
					free: formatBytes(numbers.freeBytes),
				}),
			),
		);
		// An older backend sends no numbers, and a wrong one is none.
		for (const details of [undefined, { neededBytes: "3 GB", freeBytes: -1 }]) {
			expect(
				await sentence(refused("account_conversations_no_space", details)),
			).toBe(unchanged(t("agents.accountSharing.failed.noSpaceUnmeasured")));
		}
	});

	it("says which conversation has two versions, as the person knows it", async () => {
		const conflict = (conversationId?: string) =>
			sentence(refused("account_conversations_conflict", { conversationId }));
		const account = "Work";
		expect(await conflict("conversation-1")).toBe(
			unchanged(t("agents.accountSharing.failed.conflictThis", { account })),
		);
		expect(await conflict("conversation-2")).toBe(
			unchanged(
				t("agents.accountSharing.failed.conflictNamed", {
					name: "release-notes",
					account,
				}),
			),
		);
		for (const unknown of ["conversation-3", undefined]) {
			expect(await conflict(unknown)).toBe(
				unchanged(t("agents.accountSharing.failed.conflictOther", { account })),
			);
		}
	});

	it("never says nothing changed for an agent that has stopped", async () => {
		const inUse = t("agents.accountSharing.failed.inUse");
		// Sharing failed after the stop: the backend parked the switch.
		parked("account_conversation_still_open");
		const first = await word(refused("agent_runtime_repair_required"));
		expect(accountSwitchFailureSentence(first)).toBe(stopped(inUse));
		expect(isParkedSwitch(first)).toBe(true);
		// Asked again, it is refused like any other, and the agent stays stopped.
		const again = await word(refused("account_conversations_in_use"));
		expect(accountSwitchFailureSentence(again)).toBe(stopped(inUse));
		expect(isParkedSwitch(again)).toBe(true);

		parked("provider_credential_profile_unavailable", "credential_unavailable");
		expect(await sentence(refused("agent_runtime_repair_required"))).toBe(
			stopped(t("agents.chat.runtimeRepair.signInCause")),
		);
		// The check of the new account's folder its login failed, naming the
		// account and ending in switching again (#2662).
		inspect.mockResolvedValue({
			state: "repair_required",
			operationId: "operation-1",
			failureKind: "credential_unavailable",
			providerCode: "provider_credential_profile_unavailable",
			failureCheck: "credential_overlay_wrong_type",
			targetExecutionProfile: target,
		});
		expect(await sentence(refused("agent_runtime_repair_required"))).toBe(
			stopped(
				t("agents.chat.runtimeRepair.checkCauseNamed", {
					account: "Work",
					check: t("agents.parkedCheck.switch.ownEntries"),
				}),
			),
		);
		// Also when the backend can't be asked why.
		inspect.mockRejectedValue(new Error("gone"));
		expect(await sentence(refused("agent_runtime_repair_required"))).toBe(
			stopped(t("agents.accountSwitch.unfinished")),
		);
	});

	it("keeps its sentence as text, in another window and in a waiting switch", async () => {
		const failure = await word(refused("account_conversations_in_use"));
		const said = unchanged(t("agents.accountSharing.failed.inUse"));
		for (const text of [String(failure), (failure as Error).message]) {
			expect(accountSwitchFailureSentence(new Error(text))).toBe(said);
			expect(credentialSwitchFailureDescription(text)).toBe(said);
			expect(isParkedSwitch(new Error(text))).toBe(false);
		}
		expect(credentialSwitchFailureDescription(String(sharingUnsupported()))).toBe(
			t("agents.accountSharing.unsupported"),
		);
		// A bare code, as an earlier version kept it.
		expect(
			credentialSwitchFailureDescription("account_conversations_in_use"),
		).toBe(said);
		expect(
			credentialSwitchFailureDescription("agent_runtime_repair_required"),
		).toBe(stopped(t("agents.accountSwitch.unfinished")));
	});

	it("knows a missing agreement from this app, its backend and another window", async () => {
		expect(isSharingNotAgreed(sharingNotAgreed())).toBe(true);
		expect(isSharingNotAgreed(new Error(String(sharingNotAgreed())))).toBe(true);
		expect(
			isSharingNotAgreed(
				await word(refused("account_switch_shares_conversations")),
			),
		).toBe(true);
		expect(isSharingNotAgreed(new Error("something else"))).toBe(false);
	});

	it("names what the new account's folder holds and what to do, as a start does (#2733)", async () => {
		const own = (entries: string) =>
			`the account folder has its own ${entries} where Dure links the shared ones from the provider's home; move them out of the folder and try again`;
		// From the backend's switch, which keeps the registry's code, and from
		// a switch this computer prepares itself, which has the check's own.
		for (const [error, names] of [
			[
				new DureBackendRequestError(
					"provider_credential_profile_unavailable",
					`credential_overlay_wrong_type: ${own("skills")}`,
					{ kind: "operation", disposition: "retry_same" },
				),
				["skills"],
			],
			[
				new Error(
					`credential_overlay_wrong_target: ${own("sessions and history.jsonl")}`,
				),
				["sessions", "history.jsonl"],
			],
			[
				new Error(
					`credential_overlay_wrong_type: ${own("rules, skills and 3 more")}`,
				),
				[
					"rules",
					"skills",
					t("agents.accountSwitch.moreEntries", { count: 3 }),
				],
			],
		] as const) {
			const said = unchanged(
				t("agents.accountSwitch.accountFolder", { entries: listOf(names) }),
			);
			expect(await word(error)).toBe(error);
			expect(accountSwitchFailureSentence(error)).toBe(said);
			expect(credentialSwitchFailureDescription(error.message)).toBe(said);
		}
		// Any other check is left as it is.
		expect(
			accountSwitchFailureSentence(
				new Error(
					"credential_overlay_wrong_type: managed replacement destination must be a regular file",
				),
			),
		).toBeUndefined();
		expect(inspect).not.toHaveBeenCalled();
	});

	it("names the check of the new account's folder its login failed, and what fixes it (#2662)", async () => {
		const UNAVAILABLE = "provider_credential_profile_unavailable";
		const refusedBefore = (message: string, details?: Record<string, unknown>) =>
			new DureAgentRuntimeChangeRefusal(
				new DureBackendRequestError(
					UNAVAILABLE,
					message,
					{ kind: "operation", disposition: "retry_same" },
					details,
				),
			);
		// The app names the account the switch was to move to: "work" is Work.
		const said = (check: string) =>
			t("agents.accountSwitch.targetCheck", {
				account: "Work",
				check: t(`agents.accountCheck.${check}`),
			});
		// The backend names the check beside the code, with the check's own
		// message or the code alone.
		for (const [message, check, words] of [
			[UNAVAILABLE, "credential_file_untrusted", "signInFile"],
			[UNAVAILABLE, "provider_account_login_exposed", "loginExposed"],
			[
				"credential_overlay_unwritable: write the new file: No space left on device",
				"credential_overlay_unwritable",
				"unwritable",
			],
		] as const) {
			const refused = refusedBefore(message, { reasonCheck: check });
			const failure = await word(refused);
			expect(accountSwitchFailureSentence(failure), check).toBe(said(words));
			expect(String(failure), check).not.toContain(check);
			// Whether another try may get past it stays the backend's.
			expect(failure, check).toMatchObject({ refusal: refused });
		}
		// Occupied folder conflicts wrap into an AccountSwitchFailure carrying
		// the localized safe sentence, refusal and any backend alternative
		// (#3530); unknown checks read as before.
		const own = refusedBefore(
			"credential_overlay_wrong_type: the account folder has its own skills where Dure links the shared ones from the provider's home; leave them intact; use another account or add a new one",
			{ reasonCheck: "credential_overlay_wrong_type", alternative: "spare" },
		);
		const ownFailure = await word(own);
		expect(ownFailure).toMatchObject({
			code: "account_switch_folder_in_use",
			refusal: own,
			alternative: "spare",
		});
		expect(accountSwitchFailureSentence(ownFailure)).toBe(
			unchanged(
				t("agents.accountSwitch.accountFolderNamed", {
					account: "Work",
					entries: "skills",
				}),
			),
		);
		// Survives the large-window command bridge unchanged (#3530).
		const bridgedRefusal = agentSessionWindowCommandRefusal(ownFailure);
		expect(bridgedRefusal.details?.alternative).toBe("spare");
		const bridgedError = new AgentSessionWindowCommandError(
			(ownFailure as Error).message,
			bridgedRefusal,
		);
		expect(occupiedFolderAlternative(bridgedError)).toBe("spare");
		// Live backend details.alternative is never suppressed by stale cached
		// blockedProfiles, and canonical IDs prevent offering current/target.
		const choices = [
			{ id: "home", name: "Home", dir: "/accounts/codex-home" },
			{ id: "work", name: "Work", dir: "/accounts/codex-work" },
			{
				id: "spare",
				name: "Spare",
				dir: "/accounts/codex-spare",
				blocked: {
					check: "credential_overlay_wrong_type",
					names: ["skills"],
					more: 0,
				},
			},
		];
		const choiceOf = (id: string | null | undefined) =>
			choices.find((c) => c.id === id || c.dir.endsWith(`/${id}`));
		expect(
			occupiedFolderConflictOffer({
				failure: (ownFailure as Error).message,
				currentAccountId: "codex-home",
				targetAccountId: "codex-work",
				alternativeId: "spare",
				choiceOf,
			}),
		).toEqual({ switchAlternative: { id: "spare", name: "Spare" } });
		expect(
			occupiedFolderConflictOffer({
				failure: (ownFailure as Error).message,
				currentAccountId: "codex-home",
				targetAccountId: "codex-work",
				alternativeId: "home",
				choiceOf,
			}),
		).toBeUndefined();
		for (const details of [{ reasonCheck: "credential_v9" }, undefined]) {
			expect(await sentence(refusedBefore(UNAVAILABLE, details))).toBe(
				unchanged(t("agents.chat.runtimeRepair.signInCause")),
			);
		}
		expect(inspect).not.toHaveBeenCalled();
	});

	it("says what a switch the backend already admitted waits on, and never that nothing changed (#2662)", async () => {
		const UNAVAILABLE = "provider_credential_profile_unavailable";
		// A retry of an admitted switch: the code alone, and the check it waits
		// on, from a read that didn't find it unchanged.
		const waiting = (pendingCheck: unknown) =>
			new DureBackendRequestError(
				UNAVAILABLE,
				UNAVAILABLE,
				{ kind: "operation", disposition: "retry_same" },
				{ pendingCheck },
			);
		const refusal = waiting("credential_overlay_wrong_type");
		const failure = await word(refusal);
		const words = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.accountPending.ownEntries"),
		});
		expect(accountSwitchFailureSentence(failure)).toBe(words);
		// Its sentence travels as text, to another window or a waiting switch.
		expect(accountSwitchFailureSentence(String(failure))).toBe(words);
		expect(words).not.toContain(unchanged("").trim());
		// Whether another try may get past it stays the backend's.
		expect(failure).toMatchObject({ refusal });
		// A check this app doesn't word reads as before.
		const unknown = waiting("credential_v9");
		expect(await word(unknown)).toBe(unknown);
		expect(inspect).not.toHaveBeenCalled();
	});

	it("says a switch the backend still drives after its error is under way, and lets another pick replace it only at its first stage (#2662)", async () => {
		const stop = refused("agent_runtime_stop_outcome_unknown");
		const atFirst = await word(
			new DureAgentRuntimeChangeInProgress(stop, "under_way", "admitted"),
		);
		expect(accountSwitchFailureSentence(atFirst)).toBe(
			t("agents.accountSwitch.underWay", {
				account: "Work",
				pending: t("agents.changeUnderWay.waitsForStop"),
			}),
		);
		expect(isSwitchUnderWay(atFirst)).toBe(true);
		expect(isSwitchReplaceable(atFirst)).toBe(true);
		expect(isSwitchReplaceable(String(atFirst))).toBe(true);
		// Past it, a new pick is refused, so the menu offers none.
		const later = await word(
			new DureAgentRuntimeChangeInProgress(
				refused("agent_runtime_stop_failed"),
				"under_way",
				"source_stopped",
			),
		);
		expect(accountSwitchFailureSentence(later)).toBe(
			t("agents.accountSwitch.underWay", {
				account: "Work",
				pending: t("agents.changeUnderWay.keepsTrying"),
			}),
		);
		expect(isSwitchUnderWay(String(later))).toBe(true);
		expect(isSwitchReplaceable(String(later))).toBe(false);
		// Every read ran out of time: it isn't known whether it went ahead.
		const unsure = await word(
			new DureAgentRuntimeChangeInProgress(
				refused("backend_request_deadline_exceeded"),
				"unconfirmed",
			),
		);
		expect(accountSwitchFailureSentence(unsure)).toBe(
			t("agents.accountSwitch.unconfirmed", { account: "Work" }),
		);
		expect(isSwitchUnconfirmed(String(unsure))).toBe(true);
		expect(isSwitchUnderWay(unsure)).toBe(false);
		expect(String(unsure)).not.toContain("backend_request_deadline_exceeded:");
		expect(inspect).not.toHaveBeenCalled();
	});

	it("leaves every other failure as it is, and asks the backend nothing", async () => {
		for (const error of [
			refused("provider_credential_profile_unavailable"),
			new Error("agent_runtime_source_busy"),
		]) {
			expect(await word(error)).toBe(error);
			expect(accountSwitchFailureSentence(error)).toBeUndefined();
		}
		expect(inspect).not.toHaveBeenCalled();
	});
});

describe("why a terminal agent didn't go on with Codex (#2857)", () => {
	const claude = agentFixture({ id: "agent-claude", name: "deployer", provider: "claude", runtimeBinding: managedBindingFixture() });
	const words = { name: "deployer", from: PROVIDERS.claude.label, to: PROVIDERS.codex.label };

	it("names the terminal that holds unsent text, and lets the press be made again", () => {
		for (const code of ["agent_runtime_source_busy", "agent_runtime_source_retained"]) {
			const failure = providerMoveFailure(
				claude,
				"codex",
				new DureAgentRuntimeSourceActiveError(
					new DureBackendRequestError(code, "busy", { kind: "operation", disposition: "retry_same" }, { reasonCode: "controller_input_pending" }),
				),
			);
			expect(credentialSwitchFailureDescription(failure?.message)).toBe(t("agents.move.unsentText", words));
			expect(switchMayWorkAgain(failure)).toBe(true);
		}
	});

	it("says that the conversation can't be read, and that the agent stays where no other line does", () => {
		const unread = refused("agent_runtime_provider_conversation_unavailable");
		const said = () => credentialSwitchFailureDescription(providerMoveFailure(claude, "codex", unread)?.message);
		const why = t("agents.move.conversationUnread", words);
		expect(said()).toBe(`${why} ${t("agents.move.stays", words)}`);
		useAgentAttention.setState({ recoveryWaits: { "agent-claude": Date.now() + 60_000 } });
		expect(said()).toBe(why);
		useAgentAttention.setState({ recoveryWaits: {} });
		expect(switchMayWorkAgain(providerMoveFailure(claude, "codex", unread))).toBe(false);
	});

	it("says that Dure asks about the folder first, in a Chat too", () => {
		const waiting = refused("agent_spawn_waiting_for_folder_trust");
		for (const agent of [claude, { ...claude, runtimeBinding: undefined }])
			expect(credentialSwitchFailureDescription(providerMoveFailure(agent, "codex", waiting)?.message)).toBe(
				t("agents.move.asksFolder", words),
			);
	});

	it("says that the other provider's login is still at its limit, which is no failure, in either view", () => {
		for (const agent of [claude, { ...claude, runtimeBinding: undefined }]) {
			const kept = providerMoveFailure(agent, "codex", refused("agent_runtime_wake_at_limit"));
			expect(credentialSwitchFailureDescription(kept?.message)).toBe(t("agents.move.atLimit", { to: "Codex" }));
			expect(isMoveAtLimit(kept)).toBe(true);
		}
	});

	it("leaves any other failure, and a Chat's, to the switch", () => {
		expect(providerMoveFailure(claude, "codex", refused("backend_busy"))).toBeUndefined();
		const chat = { ...claude, runtimeBinding: undefined };
		expect(providerMoveFailure(chat, "codex", refused("agent_runtime_provider_conversation_unavailable"))).toBeUndefined();
	});
});
