import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	accountSwitchFailure,
	accountSwitchFailureSentence,
	isParkedSwitch,
	isSharingNotAgreed,
	sharingNotAgreed,
	sharingUnsupported,
} from "@/lib/agents/accountSwitchFailure";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { t } from "@/lib/i18n";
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
	const parked = (providerCode: string, failureKind = "runtime_unavailable") =>
		inspect.mockResolvedValue({
			state: "repair_required",
			operationId: "operation-1",
			failureKind,
			providerCode,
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
		for (const [error, entries] of [
			[
				new DureBackendRequestError(
					"provider_credential_profile_unavailable",
					`credential_overlay_wrong_type: ${own("skills")}`,
					{ kind: "operation", disposition: "retry_same" },
				),
				"skills",
			],
			[
				new Error(
					`credential_overlay_wrong_target: ${own("sessions and history.jsonl")}`,
				),
				"sessions and history.jsonl",
			],
		] as const) {
			const said = unchanged(
				t("agents.accountSwitch.accountFolder", { entries }),
			);
			expect(await word(error)).toBe(error);
			expect(accountSwitchFailureSentence(error)).toBe(said);
			expect(credentialSwitchFailureDescription(error.message)).toBe(said);
			expect(said).toContain(entries);
		}
		// Another check the backend names is said in its words.
		const exposed =
			"This account's sign-in can be read by other users of this computer";
		expect(
			accountSwitchFailureSentence(
				new Error(`provider_account_login_exposed: ${exposed}.`),
			),
		).toBe(
			unchanged(t("agents.accountSwitch.accountCheck", { check: exposed })),
		);
		// A check with a path stays on its host.
		expect(
			accountSwitchFailureSentence(
				new Error("credential_overlay_io: inspect /home/someone/.dure: denied"),
			),
		).toBeUndefined();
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
