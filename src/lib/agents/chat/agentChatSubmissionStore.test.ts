// @vitest-environment jsdom
import { pageWork } from "@/lib/workspace/performance/pageWork";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	normalizePersistedState,
	type PersistedAppState,
} from "@/lib/persistence/persistedAppState";
import { convergePersistedAppState } from "@/lib/persistence/persistedAppStateConvergence";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import {
	DURABLE_APP_STORE_NAME,
	durableAppStorage,
	PERSIST_VERSION,
	rehydrateAppStoreFromDurableStorage,
	useStore,
} from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	type AgentChatSubmission,
	agentChatSubmissionKey,
	normalizeAgentChatSubmissions,
	submissionBelongsToRoute,
} from "./agentChatSubmission";
import { agentChatSubmissionStore } from "./agentChatSubmissionStore";

function submission(id: string, backend = "backend"): AgentChatSubmission {
	return {
		agentId: "agent-1",
		kind: "start",
		routeAuthority: testDureBackendRouteAuthority(backend, "generation-1"),
		request: {
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			clientMessageId: id,
			turnId: `turn-${id}`,
			input: `input ${id}`,
			requestedAtMs: 1,
			runtime: { runtimeGeneration: "runtime-1", providerEpoch: "epoch-1" },
		},
	};
}

beforeEach(async () => {
	await durableAppStorage.flush();
	await durableAppStorage.transact(DURABLE_APP_STORE_NAME, () => ({
		value: {
			version: PERSIST_VERSION,
			state: normalizePersistedState({ chatSubmissions: {} }),
		},
		result: undefined,
	}));
	await rehydrateAppStoreFromDurableStorage();
});

describe("durable chat submissions", () => {
	it("keeps a held message with its backend when the profile is linked to another Host, and with no other backend", () => {
		const route = testDureBackendRouteAuthority("backend", "generation-1", "build");
		if (route.target.source !== "ssh") throw new Error("expected an SSH route");
		const { target } = route;
		const linkedTo = (appHostId: string) => ({
			...route,
			target: { ...target, appHostId },
		});
		// As an earlier version kept it, and as kept before the link changed.
		for (const routeAuthority of [route, linkedTo("ssh-build")]) {
			const held = { ...submission("held"), routeAuthority };
			expect(submissionBelongsToRoute(held, linkedTo("ssh-build-2"))).toBe(true);
			for (const other of [
				{ ...linkedTo("ssh-build"), backend: { ...route.backend, id: "other" } },
				{
					...route,
					target: { ...target, remote: { ...target.remote, host: "other.example.test" } },
				},
			]) {
				expect(submissionBelongsToRoute(held, other)).toBe(false);
			}
		}
	});

	it("persists queue editing separately from delivery with the same input identity", async () => {
		const delivery = { ...submission("queued"), kind: "enqueue" as const };
		const edit = { ...delivery, kind: "edit" as const };
		await agentChatSubmissionStore.put(delivery);
		await agentChatSubmissionStore.put(edit);
		await agentChatSubmissionStore.remove(delivery);
		await rehydrateAppStoreFromDurableStorage();
		expect(
			await agentChatSubmissionStore.list("agent-1", "interaction-1"),
		).toEqual([edit]);
		await agentChatSubmissionStore.remove(edit);
		expect(
			await agentChatSubmissionStore.list("agent-1", "interaction-1"),
		).toEqual([]);
	});
	it("sees a message another window kept, without reading the state again for every event", async () => {
		const before = pageWork.counts["read.chatSubmissions"];
		const list = () => agentChatSubmissionStore.list("agent-1", "interaction-1");
		const parse = vi.spyOn(JSON, "parse");
		try {
			expect(await list()).toEqual([]);
			parse.mockClear();
			for (let event = 0; event < 20; event += 1) expect(await list()).toEqual([]);
			expect(pageWork.counts["read.chatSubmissions"]).toBe(before + 21);
			expect(parse).not.toHaveBeenCalled();
		} finally {
			parse.mockRestore();
		}

		const kept = submission("elsewhere");
		const otherWindow = createReferenceAwareLocalStorage<PersistedAppState>({
			convergeState: convergePersistedAppState,
		});
		const write = (inputs: AgentChatSubmission[]) =>
			otherWindow.transact(DURABLE_APP_STORE_NAME, (current) => ({
				value: {
					version: PERSIST_VERSION,
					state: {
						...normalizePersistedState(current?.state),
						chatSubmissions: Object.fromEntries(
							inputs.map((input) => [agentChatSubmissionKey(input), input]),
						),
					},
				},
				result: undefined,
			}));
		await write([kept]);
		expect(await list()).toEqual([kept]);
		expect(await agentChatSubmissionStore.list("agent-1", "another")).toEqual([]);
		await write([]);
		expect(await list()).toEqual([]);
	});

	it("preserves multiple submissions across projection writes and app rehydration", async () => {
		const a = submission("a"),
			b = submission("b");
		await Promise.all([
			agentChatSubmissionStore.put(a),
			agentChatSubmissionStore.put(b),
		]);
		useStore.getState().setFileTreeSelected("/repo", "/repo/readme");
		await durableAppStorage.flush();
		await rehydrateAppStoreFromDurableStorage();
		expect(
			await agentChatSubmissionStore.list("agent-1", "interaction-1"),
		).toEqual([a, b]);
		expect(Object.keys(useStore.getState().chatSubmissions ?? {})).toHaveLength(
			2,
		);
	});

	it("does not resurrect a confirmed submission when a stale window saves unrelated preferences", async () => {
		const a = submission("a");
		await agentChatSubmissionStore.put(a);
		const otherWindow = createReferenceAwareLocalStorage<PersistedAppState>({
			convergeState: convergePersistedAppState,
		});
		const ancestor = await otherWindow.getItem(DURABLE_APP_STORE_NAME);
		expect(ancestor).not.toBeNull();
		await agentChatSubmissionStore.remove(a);
		otherWindow.setItem(DURABLE_APP_STORE_NAME, {
			...ancestor!,
			state: { ...ancestor!.state, language: "ko" },
		});
		await otherWindow.flush();
		expect(
			await agentChatSubmissionStore.list("agent-1", "interaction-1"),
		).toEqual([]);
	});

	it("retains identical message IDs on distinct backends and refuses altered replay content", async () => {
		const a = submission("a"),
			foreign = submission("a", "other-backend");
		await agentChatSubmissionStore.put(a);
		await agentChatSubmissionStore.put(foreign);
		await agentChatSubmissionStore.put(a);
		await expect(
			agentChatSubmissionStore.put({
				...a,
				request: { ...a.request, input: "changed" },
			}),
		).rejects.toThrow("conflict");
		await agentChatSubmissionStore.remove(a);
		expect(
			await agentChatSubmissionStore.list("agent-1", "interaction-1"),
		).toEqual([foreign]);
	});

	it("keeps the person's mark on a retained submission and refuses any other", () => {
		const typed = { ...submission("typed"), inputOrigin: "person" as const };
		const other = { ...submission("other"), inputOrigin: "agent" };
		expect(
			normalizeAgentChatSubmissions({
				[agentChatSubmissionKey(typed)]: typed,
				[agentChatSubmissionKey(submission("other"))]: other,
			}),
		).toEqual({ [agentChatSubmissionKey(typed)]: typed });
	});

	it("rejects mis-keyed stored identities while retaining a complete original request", () => {
		const a = submission("a");
		expect(
			normalizeAgentChatSubmissions({
				wrong: a,
				[agentChatSubmissionKey(a)]: a,
			}),
		).toEqual({ [agentChatSubmissionKey(a)]: a });
	});
});
