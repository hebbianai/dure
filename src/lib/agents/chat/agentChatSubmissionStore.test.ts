// @vitest-environment jsdom
import { pageWork } from "@/lib/workspace/performance/pageWork";
import { beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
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
import { conversationClientFixture } from "@/test/agentConversationClientFixture";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { AgentChatSessionController } from "./agentChatSessionController";
import type { AgentTimelinePageV1 } from "./agentConversationContract";
import {
	type AgentChatSubmission,
	agentChatSubmissionKey,
	normalizeAgentChatSubmissions,
	submissionBelongsToRoute,
} from "./agentChatSubmission";
import { agentChatSubmissionStore } from "./agentChatSubmissionStore";

// Stand in for native events. Both writers announce commits.
const events = vi.hoisted(() => {
	const listeners = new Set<(event: { payload: unknown }) => void>();
	return {
		async emitWhenReady(_event: string, payload: unknown) {
			for (const listener of listeners) listener({ payload });
		},
		async listenWhenReady(
			_event: string,
			listener: (event: { payload: unknown }) => void,
		) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};
});
vi.mock("@/lib/platform/tauriBridge", () => events);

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

function otherWindowWriter() {
	const otherWindow = createReferenceAwareLocalStorage<PersistedAppState>({
		convergeState: convergePersistedAppState,
		onCommitted: (store) =>
			void events.emitWhenReady("dure://persistence/store-changed", { source: "peer", store }),
	});
	return (inputs: AgentChatSubmission[]) =>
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
}

function hold() {
	let finish!: () => void;
	const held = new Promise<void>((resolve) => {
		finish = resolve;
	});
	return { held, finish };
}

function chat(agentId = "agent-1", interactionSessionId = "interaction-1") {
	const base = chatComposerSessionFixture("claude").page!;
	const page: AgentTimelinePageV1 = {
		...base,
		binding: { ...base.binding, agentId, interactionSessionId },
		liveText: [],
		rows: [],
		finalCursor: { epoch: base.binding.timelineEpoch, sequence: 0 },
	};
	const client = conversationClientFixture(() => page, {
		deliverInput: vi.fn(async () => "started" as const),
	});
	const answer = client.read;
	const read = vi.spyOn(client, "read");
	const controller = new AgentChatSessionController({
		agentId,
		interactionSessionId,
		client,
	});
	onTestFinished(() => controller.stop());
	return { controller, client, read, page, answer };
}

async function startThree() {
	// Neither half of the conversation identity is enough on its own.
	const chats = [chat(), chat("agent-2"), chat("agent-1", "interaction-2")];
	for (const { controller } of chats) controller.start();
	await vi.dynamicImportSettled();
	for (const { controller, read } of chats) {
		expect(controller.getSnapshot().phase).toBe("ready");
		read.mockClear();
	}
	return {
		...chats[0],
		async counts() {
			await vi.dynamicImportSettled();
			return chats.map(({ read }) => read.mock.calls.length);
		},
	};
}

describe("conversation reads after a saved-state write", () => {
	it("ignores a preference write and reads only the Chat that kept or removed input", async () => {
		const { controller, counts } = await startThree();
		useStore.getState().setFileTreeSelected("/repo", "/repo/file");
		await durableAppStorage.flush();
		expect(await counts()).toEqual([0, 0, 0]);

		const input = submission("local");
		await agentChatSubmissionStore.put(input);
		expect(await counts()).toEqual([1, 0, 0]);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		useStore.getState().setFileTreeSelected("/repo", "/repo/other");
		await durableAppStorage.flush();
		expect(await counts()).toEqual([1, 0, 0]);
		await agentChatSubmissionStore.remove(input);
		expect(await counts()).toEqual([2, 0, 0]);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
	});

	it("follows another window's edit, including changed text under the same key", async () => {
		const { controller, counts } = await startThree();
		const write = otherWindowWriter();
		const edit = { ...submission("peer"), kind: "edit" as const };
		await write([edit]);
		expect(await counts()).toEqual([1, 0, 0]);
		await write([{ ...edit, request: { ...edit.request, input: "new words" } }]);
		expect(await counts()).toEqual([2, 0, 0]);
		expect(controller.getSnapshot().pendingQueueEdits).toEqual([
			{ clientMessageId: "peer", preview: "new words" },
		]);
		await write([]);
		expect(await counts()).toEqual([3, 0, 0]);
		expect(controller.getSnapshot().pendingQueueEdits).toEqual([]);
	});

	it("reads only the sending Chat for one successful send with three open Chats", async () => {
		const { controller, client, counts } = await startThree();
		await controller.send("One message");
		expect(client.deliverInput).toHaveBeenCalledOnce();
		expect(await counts()).toEqual([3, 0, 0]);
	});

	it.each(["send", "retry"] as const)("confirms a message the backend took when the answer to its %s is lost", async (action) => {
		const { controller, client, counts } = await startThree();
		const inspect = vi.mocked(client.inspectInput);
		const lose = (taken: boolean) =>
			vi.mocked(client.deliverInput).mockImplementationOnce(async () => {
				// Every read the send itself causes ends before its answer is lost.
				await vi.dynamicImportSettled();
				if (taken) {
					const [kept] = await agentChatSubmissionStore.list("agent-1", "interaction-1");
					inspect.mockResolvedValue({ kind: "turn", state: "accepted", intent: kept.request });
				}
				throw new Error("answer lost");
			});
		lose(action === "send");
		await expect(controller.send("One message")).rejects.toThrow("answer lost");
		await counts();
		if (action === "retry") {
			expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
			lose(true);
			await expect(controller.retryTurn()).rejects.toThrow("answer lost");
			await counts();
		}
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(await agentChatSubmissionStore.list("agent-1", "interaction-1")).toEqual([]);
	});

	it("shows a peer's message when its record is removed during the first read", async () => {
		const { controller, read, page, answer, counts } = await startThree();
		const write = otherWindowWriter();
		const { held, finish } = hold();
		read.mockImplementationOnce(async (...args) => {
			await held;
			return answer(...args);
		});
		const input = submission("during");
		await write([input]);
		await vi.waitFor(() => expect(read).toHaveBeenCalledOnce());
		const cursor = { ...page.finalCursor, sequence: 1 };
		const body = {
			type: "message",
			role: "user",
			markdown: input.request.input,
		} as const;
		read.mockResolvedValueOnce({
			backend: input.routeAuthority.backend,
			routeAuthority: input.routeAuthority,
			read: {
				type: "page",
				page: {
					...page,
					finalCursor: cursor,
					rows: [
						{
							cursor,
							item: {
								itemId: "message",
								turnId: input.request.turnId,
								clientMessageId: input.request.clientMessageId,
								providerMessageId: null,
								createdAtMs: 1,
								body,
							},
						},
					],
				},
			},
		});
		await write([]);
		finish();
		expect(await counts()).toEqual([2, 0, 0]);
		expect(controller.getSnapshot().error).toBeUndefined();
		expect(controller.getSnapshot().reconnecting).toBe(false);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(controller.getSnapshot().page?.rows[0].item.body).toEqual(body);
	});

	it.each(["accepted", "canceled"] as const)("retires %s input in its own Chat", async (state) => {
		const { controller, client, counts } = await startThree();
		const input = submission(state);
		vi.mocked(client.inspectInput).mockResolvedValue(
			state === "accepted"
				? { kind: "turn", state, intent: input.request }
				: { kind: "queued", state, intent: input.request },
		);
		await otherWindowWriter()([input]);
		expect(await counts()).toEqual([2, 0, 0]);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(await agentChatSubmissionStore.list("agent-1", "interaction-1")).toEqual([]);
	});

	it("catches a removal before the store listener finishes installing", async () => {
		const write = otherWindowWriter();
		await write([submission("early")]);
		const { controller, read } = chat();
		const { held, finish } = hold();
		const listen = events.listenWhenReady;
		const installing = vi.spyOn(events, "listenWhenReady").mockImplementationOnce(async (...args) => {
			await held;
			return listen(...args);
		});
		onTestFinished(() => installing.mockRestore());
		controller.start();
		await vi.dynamicImportSettled();
		expect(installing).toHaveBeenCalledOnce();
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		expect(read).not.toHaveBeenCalled();
		await write([]);
		await vi.dynamicImportSettled();
		expect(read).not.toHaveBeenCalled();
		finish();
		await vi.dynamicImportSettled();
		expect(read).toHaveBeenCalledOnce();
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
	});

	it("sees a commit while the initial list is resolving, before the first read", async () => {
		const { controller, read } = chat();
		const list = agentChatSubmissionStore.list;
		const { held, finish } = hold();
		const first = vi.spyOn(agentChatSubmissionStore, "list").mockImplementationOnce(async (...args) => {
			const inputs = await list(...args);
			await held;
			return inputs;
		});
		onTestFinished(() => first.mockRestore());
		controller.start();
		await vi.dynamicImportSettled();
		expect(first).toHaveBeenCalledOnce();
		await otherWindowWriter()([submission("initial")]);
		finish();
		await vi.dynamicImportSettled();
		expect(read).toHaveBeenCalledOnce();
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
	});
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
		const write = otherWindowWriter();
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
