import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	accountsToShare,
	AccountSharingNotAgreedError,
	isSharingNotAgreed,
	readAccountsToShare,
	sharingFailure,
} from "@/lib/agents/accountConversationSharing";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { OwnConversations } from "@/lib/ipc/dureAccountRecovery";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";

const own = (referenceId: string, staysBehind = 0): OwnConversations => ({
	profile: {
		schemaVersion: 1,
		providerId: "antigravity",
		referenceId,
		credentialGeneration: `generation-${referenceId}`,
	},
	keptFolder: `~/kept/${referenceId}`,
	staysBehind,
});

const started = agentFixture({
	id: "agent-agy",
	provider: "antigravity",
	projectId: "project-1",
	conversationId: "conversation-1",
	runtimeBinding: { ...managedBindingFixture(), credentialId: "home" },
});

const refused = (code: string, message: string) =>
	new DureBackendRequestError(code, message, {
		kind: "operation",
		disposition: "terminal",
	});

describe("which accounts a switch changes (#2046)", () => {
	const get = vi.fn();
	const client = vi.fn(() => ({ get }) as never);

	beforeEach(() => {
		get.mockReset().mockResolvedValue({
			ownConversations: [own("home", 2), own("work"), own("elsewhere")],
		});
		client.mockClear();
		useStore.setState({
			agents: [started],
			projects: [{ id: "project-1", path: "/work/app", kind: "local" } as Project],
			sessionAgentRuntimeState: {},
		});
	});

	it("names the account it leaves and the one it moves to, and no other", () => {
		const all = [own("home", 2), own("work"), own("elsewhere")];
		expect(accountsToShare(all, "home", "work")).toEqual([
			{ accountId: "home", keptFolder: "~/kept/home", staysBehind: 2 },
			{ accountId: "work", keptFolder: "~/kept/work", staysBehind: 0 },
		]);
		expect(accountsToShare(all, null, null)).toEqual([]);
		expect(accountsToShare([], "home", "work")).toEqual([]);
	});

	it("asks the agent's own backend, and only for a provider that needs it", async () => {
		expect(
			(await readAccountsToShare(started, "work", client)).map(
				({ accountId }) => accountId,
			),
		).toEqual(["home", "work"]);
		expect(client).toHaveBeenCalledWith("local");
		expect(get).toHaveBeenCalledWith("antigravity");

		get.mockClear();
		expect(
			await readAccountsToShare({ ...started, provider: "claude" }, "work", client),
		).toEqual([]);
		expect(get).not.toHaveBeenCalled();
	});

	it("says when the backend is too old to share, instead of switching", async () => {
		get.mockResolvedValue({ ownConversations: null });
		await expect(readAccountsToShare(started, "work", client)).rejects.toThrow(
			t("agents.accountSharing.unsupported"),
		);
	});

	it("knows a missing agreement from this app, its backend and another window", () => {
		expect(isSharingNotAgreed(new AccountSharingNotAgreedError())).toBe(true);
		expect(
			isSharingNotAgreed(refused("account_switch_shares_conversations", "x")),
		).toBe(true);
		// A large window gets the owner's error as text.
		expect(
			isSharingNotAgreed(new Error(String(new AccountSharingNotAgreedError()))),
		).toBe(true);
		expect(isSharingNotAgreed(new Error("something else"))).toBe(false);
	});

	it("words each refusal here and keeps the backend's sentence that says more", () => {
		const sentence = "conversation 1111 is already in the shared folder";
		expect(
			sharingFailure(refused("account_conversations_conflict", sentence)),
		).toEqual({
			text: t("agents.accountSharing.failed.conflict"),
			detail: sentence,
		});
		expect(
			sharingFailure(refused("account_conversations_no_space", "3.0 GB"))?.text,
		).toBe(t("agents.accountSharing.failed.noSpace"));
		expect(
			sharingFailure(refused("account_conversations_io", "read: denied"))?.text,
		).toBe(t("agents.accountSharing.failed.other"));
		// No sentence, or one that names a place on that computer: ours says it.
		for (const said of ["account_conversations_io", "read /home/x: denied"]) {
			expect(sharingFailure(refused("account_conversations_io", said))).toEqual({
				text: t("agents.accountSharing.failed.other"),
			});
		}
		expect(sharingFailure(new AccountSharingNotAgreedError())).toEqual({
			text: t("agents.accountSharing.notAgreed"),
		});
		expect(sharingFailure(new Error("agent_runtime_source_busy"))).toBeUndefined();
	});
});
