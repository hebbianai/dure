import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import { getManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent, DeferredCredentialSwitchIntentV1 } from "@/types";
import {
	applyWaitingChangeNow,
	removeFromWaitingChange,
} from "./agentRuntimeAtRestActions";

const mocks = vi.hoisted(() => ({
	atRest: vi.fn(),
	applyOwn: vi.fn(),
	cancelOwn: vi.fn(),
	worded: vi.fn(),
}));
vi.mock("./agentRuntimeTransitionAction", () => ({
	transitionAgentRuntimeAtRest: mocks.atRest,
}));
vi.mock("@/lib/sessions/credentials/deferredCredentialSwitchRuntime", () => ({
	applyDeferredCredentialSwitchNow: mocks.applyOwn,
	cancelDeferredCredentialSwitch: mocks.cancelOwn,
}));
vi.mock("@/lib/agents/accountSwitchFailure", () => ({
	accountSwitchFailure: mocks.worded,
}));

const target = { agentId: "agent-1" };
const kept = (choice: AgentRuntimeAtRestV1["choice"]): AgentRuntimeAtRestV1 => ({
	changeId: "change-1",
	askedRevision: 7,
	choice,
	askedAtMs: 1_000,
	deadlineMs: 2_000,
});
/** The app's own switch, for a terminal agent with no backend switch. */
const own = {
	requestId: "request-1",
	targetCredentialId: "work",
} as DeferredCredentialSwitchIntentV1;

function agentWith(patch: Partial<Agent>) {
	useStore.setState({ agents: [managedAgentFixture(patch)] });
}

beforeEach(() => {
	vi.resetAllMocks();
	mocks.atRest.mockResolvedValue({ kind: "applied", result: {} });
	agentWith({});
});

describe("taking a part out of the change that waits for an agent's rest", () => {
	it("asks nothing when nothing waits", async () => {
		await expect(removeFromWaitingChange(target, "settings")).resolves.toBe(
			false,
		);
		expect(mocks.atRest).not.toHaveBeenCalled();
		expect(mocks.cancelOwn).not.toHaveBeenCalled();
	});

	it.each([
		["account", { account: "drop" }],
		["settings", { settings: "drop" }],
		["chat", { chat: "drop" }],
	] as const)("is one request to the agent's backend without the %s", async (part, edit) => {
		agentWith({ atRest: kept({ account: { id: "work" }, effort: { id: "low" } }) });
		await expect(
			removeFromWaitingChange({ ...target, backendProfileId: "local" }, part),
		).resolves.toBe(true);
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith({
			agentId: "agent-1",
			backendProfileId: "local",
			edit,
		});
	});

	it("asks nothing while this window applies the change: that request already ends it", async () => {
		agentWith({ atRest: kept({ effort: { id: "low" } }) });
		let removed: boolean | undefined;
		mocks.atRest.mockImplementationOnce(async () => {
			removed = await removeFromWaitingChange(target, "settings");
			return { kind: "applied", result: {} };
		});
		await applyWaitingChangeNow(target);
		expect(removed).toBe(false);
		expect(mocks.atRest).toHaveBeenCalledOnce();
	});

	// A surface that was closed and opened again has lost its own lock.
	it("asks nothing while this window already takes a part out, and again once that has answered", async () => {
		agentWith({ atRest: kept({ effort: { id: "low" } }) });
		let finish = () => {};
		mocks.atRest.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					finish = () => resolve({ kind: "applied", result: {} });
				}),
		);
		const first = removeFromWaitingChange(target, "settings");
		await expect(removeFromWaitingChange(target, "settings")).resolves.toBe(
			false,
		);
		finish();
		await expect(first).resolves.toBe(true);
		expect(mocks.atRest).toHaveBeenCalledOnce();
		// A removal that was refused leaves the agent open to the next one.
		mocks.atRest.mockRejectedValueOnce(new Error("refused"));
		await expect(removeFromWaitingChange(target, "settings")).rejects.toThrow(
			"refused",
		);
		await expect(removeFromWaitingChange(target, "settings")).resolves.toBe(
			true,
		);
	});

	it("cancels the app's own switch by the request that names it", async () => {
		agentWith({ pendingCredentialSwitch: own });
		mocks.cancelOwn.mockReturnValue(true);
		await expect(removeFromWaitingChange(target, "account")).resolves.toBe(
			true,
		);
		expect(mocks.cancelOwn).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"request-1",
		);
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it.each(["settings", "chat"] as const)(
		"takes no %s out of the app's own switch, which is an account alone",
		async (part) => {
			agentWith({ pendingCredentialSwitch: own });
			await expect(removeFromWaitingChange(target, part)).resolves.toBe(false);
			expect(mocks.cancelOwn).not.toHaveBeenCalled();
			expect(mocks.atRest).not.toHaveBeenCalled();
		},
	);
});

describe("applying the change that waits at once", () => {
	it("is the one request, marked as applying now, while the agent shows as changing", async () => {
		agentWith({ atRest: kept({ effort: { id: "low" } }) });
		mocks.atRest.mockImplementation(async () => {
			expect(getManagedCredentialSwitchTransition("agent-1")).toBe(true);
			return { kind: "applied", result: {} };
		});
		await applyWaitingChangeNow(target, { chat: true });
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith({
			agentId: "agent-1",
			edit: { chat: true },
			now: true,
		});
		expect(getManagedCredentialSwitchTransition("agent-1")).toBe(false);
	});

	it("says a failed account switch in the account's words", async () => {
		agentWith({ atRest: kept({ account: { id: "work" } }) });
		const refused = new Error("provider_credential_profile_unavailable");
		const worded = new Error("worded");
		mocks.atRest.mockRejectedValue(refused);
		mocks.worded.mockResolvedValue(worded);
		await expect(applyWaitingChangeNow(target)).rejects.toBe(worded);
		expect(mocks.worded).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"work",
			refused,
		);
	});

	it("keeps another failure as it is", async () => {
		agentWith({ atRest: kept({ effort: { id: "low" } }) });
		const refused = new Error("client_agent_runtime_transition_conflict");
		mocks.atRest.mockRejectedValue(refused);
		await expect(applyWaitingChangeNow(target)).rejects.toBe(refused);
		expect(mocks.worded).not.toHaveBeenCalled();
	});

	// A surface catches what the request rejects with; an agent that left
	// meanwhile must not escape that as a throw.
	it("rejects, and never throws, when its agent is gone", async () => {
		useStore.setState({ agents: [] });
		let asked: Promise<void> | undefined;
		expect(() => {
			asked = applyWaitingChangeNow(target);
		}).not.toThrow();
		await expect(asked).rejects.toThrow(
			"client_agent_runtime_transition_missing",
		);
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it("applies the app's own switch through its own runtime", async () => {
		agentWith({ pendingCredentialSwitch: own });
		mocks.applyOwn.mockResolvedValue(undefined);
		await applyWaitingChangeNow(target);
		expect(mocks.applyOwn).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"request-1",
		);
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it("refuses to lay more over the app's own switch instead of dropping it", async () => {
		agentWith({ pendingCredentialSwitch: own });
		await expect(applyWaitingChangeNow(target, { chat: true })).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(mocks.applyOwn).not.toHaveBeenCalled();
		expect(mocks.atRest).not.toHaveBeenCalled();
	});
});
