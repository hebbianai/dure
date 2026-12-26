import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type {
	Agent,
	DeferredCredentialSwitchIntentV1,
	PendingChatHandoverV1,
} from "@/types";
import {
	installSavedChangeHandOver,
	savedChangeForBackend,
} from "./agentRuntimeAtRestHandOver";

const source = {
	model: "opus",
	effort: "high",
	permissionMode: "default",
} as const;
/** A switch this app saved for a backend-run agent before the update. */
const saved = (
	patch: Partial<DeferredCredentialSwitchIntentV1> = {},
): DeferredCredentialSwitchIntentV1 =>
	({
		schemaVersion: 1,
		requestId: "request-1",
		sourceCredentialId: "home",
		targetCredentialId: "work",
		sourceSelectionRevision: 7,
		...patch,
	}) as DeferredCredentialSwitchIntentV1;
const move = { requestId: "move-1" } as PendingChatHandoverV1;
const runtime = { revision: "4" } as HmuxAgentRuntimeState;

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const current = (): Agent => useStore.getState().agents[0];

describe("what this app saved for an agent's backend before the update", () => {
	it("is nothing for an agent with nothing saved, or with the app's own switch", () => {
		expect(savedChangeForBackend({})).toBeUndefined();
		expect(
			savedChangeForBackend({
				pendingCredentialSwitch: saved({ sourceSelectionRevision: undefined }),
			}),
		).toBeUndefined();
	});

	it("is the account, with the agreement its person gave", () => {
		expect(
			savedChangeForBackend({
				pendingCredentialSwitch: saved({ shareConversations: true }),
			}),
		).toEqual({ edit: { account: { id: "work" } }, shareConversations: true });
	});

	it("is the model and effort alone when the account stays, over what the agent runs with", () => {
		const change = savedChangeForBackend({
			pendingCredentialSwitch: saved({
				targetCredentialId: "home",
				targetLaunchSelection: {
					model: "sonnet",
					effort: null,
					permissionMode: "skip_permissions",
				},
			}),
		});
		expect(change?.edit.account).toBeUndefined();
		const { settings } = change?.edit ?? {};
		if (typeof settings !== "function") throw new Error("no settings saved");
		// A permission mode can't wait: the agent keeps the one it runs with.
		expect(settings(source)).toEqual({
			model: "sonnet",
			effort: null,
			permissionMode: "default",
		});
	});

	it("is the move into Chat, with whatever else was saved", () => {
		expect(savedChangeForBackend({ pendingChatHandover: move })).toEqual({
			edit: { chat: true },
		});
		expect(
			savedChangeForBackend({
				pendingCredentialSwitch: saved(),
				pendingChatHandover: move,
			}),
		).toEqual({ edit: { account: { id: "work" }, chat: true } });
	});
});

describe("handing the saved changes to each agent's backend", () => {
	let stop: (() => void) | undefined;
	const ask = vi.fn();
	const knowRuntime = () =>
		useStore.setState({
			sessionAgentRuntimeState: { [current().sessionId]: runtime },
		});

	beforeEach(() => {
		ask.mockReset().mockResolvedValue({ kind: "waits" });
		useStore.setState({
			agents: [
				managedAgentFixture({
					pendingCredentialSwitch: saved(),
					pendingChatHandover: move,
				}),
			],
			sessionAgentRuntimeState: {},
		});
	});
	afterEach(() => {
		stop?.();
		stop = undefined;
	});

	it("waits until the agent's runtime is known, then asks once and keeps nothing here", async () => {
		stop = installSavedChangeHandOver(ask);
		await flush();
		expect(ask).not.toHaveBeenCalled();

		knowRuntime();
		await flush();
		expect(ask).toHaveBeenCalledExactlyOnceWith({
			agentId: current().id,
			edit: { account: { id: "work" }, chat: true },
		});
		expect(current().pendingCredentialSwitch).toBeUndefined();
		expect(current().pendingChatHandover).toBeUndefined();

		// Later changes of the store ask nothing again.
		useStore.setState((state) => ({ agents: [...state.agents] }));
		await flush();
		expect(ask).toHaveBeenCalledOnce();
	});

	it("keeps nothing here either when the backend refuses", async () => {
		ask.mockRejectedValue(new Error("agent_runtime_source_busy"));
		knowRuntime();
		stop = installSavedChangeHandOver(ask);
		await flush();
		expect(ask).toHaveBeenCalledOnce();
		expect(current().pendingCredentialSwitch).toBeUndefined();
		expect(current().pendingChatHandover).toBeUndefined();
	});

	it("leaves the app's own switch where it is", async () => {
		const own = saved({ sourceSelectionRevision: undefined });
		useStore.setState({
			agents: [managedAgentFixture({ pendingCredentialSwitch: own })],
		});
		knowRuntime();
		stop = installSavedChangeHandOver(ask);
		await flush();
		expect(ask).not.toHaveBeenCalled();
		expect(current().pendingCredentialSwitch).toEqual(own);
	});
});
