import { beforeEach, describe, expect, it, vi } from "vitest";

const create = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc", async (original) => {
	const ipc = await original<typeof import("@/lib/ipc")>();
	return { ...ipc, hmux: { ...ipc.hmux, advanceManagedCreate: create } };
});

import { resumeExactManagedAgentPane } from "@/lib/sessions/managed/managedExactConversationResume";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type {
	AccountProfile,
	DeferredCredentialSwitchIntentV1,
	Provider,
} from "@/types";

describe("Resume while an account switch waits", () => {
	beforeEach(() => {
		create.mockReset().mockRejectedValue(new Error("not started here"));
	});

	// No backend takes part in a Resume. Only one can take a conversation that
	// is found by its account to another account (#2046).
	it.each([
		["codex", "work"],
		["antigravity", "home"],
	] as const)("starts %s on %s", async (provider: Provider, account) => {
		const accounts = ["home", "work"].map(
			(id): AccountProfile => ({
				id,
				provider,
				name: id,
				dir: `/accounts/${provider}-${id}`,
			}),
		);
		const agent = agentFixture({
			id: "agent-1",
			provider,
			conversationId: "conversation-1",
			runtimeBinding: { ...managedBindingFixture(), credentialId: "home" },
			pendingCredentialSwitch: {
				sourceCredentialId: "home",
				targetCredentialId: "work",
			} as DeferredCredentialSwitchIntentV1,
		});
		useStore.setState({ agents: [agent], accounts });
		await expect(
			resumeExactManagedAgentPane(agent.id, "agent:agent-1", "conversation-1"),
		).rejects.toThrow("not started here");
		expect(create.mock.calls[0][0]).toMatchObject({
			credentialId: account,
			credentialDirectory: `/accounts/${provider}-${account}`,
		});
	});

	it("resumes on a login that goes by its folder's name", async () => {
		const agent = agentFixture({
			id: "agent-1",
			provider: "codex",
			conversationId: "conversation-1",
			runtimeBinding: { ...managedBindingFixture(), credentialId: "codex-work" },
		});
		useStore.setState({
			agents: [agent],
			accounts: [
				{
					id: "acc-work",
					provider: "codex",
					name: "work",
					dir: "/accounts/codex-work",
				},
			],
		});
		await expect(
			resumeExactManagedAgentPane(agent.id, "agent:agent-1", "conversation-1"),
		).rejects.toThrow("not started here");
		expect(create.mock.calls[0][0]).toMatchObject({
			credentialId: "codex-work",
			credentialDirectory: "/accounts/codex-work",
		});
	});
});
