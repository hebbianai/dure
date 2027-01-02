import { beforeEach, describe, expect, it } from "vitest";
import { agentPinKey, pinnedAgents } from "@/lib/agents/agentPin";
import { normalizePersistedState } from "@/lib/persistence/persistedAppState";
import {
	DURABLE_APP_STORE_NAME,
	durableAppStorage,
	PERSIST_VERSION,
	rehydrateAppStoreFromDurableStorage,
	useStore,
} from "@/store";
import { agentFixture } from "@/test/agentFixtures";

beforeEach(() => {
	useStore.setState({ pinnedPanes: { "desk:term:1": true } });
});

describe("an agent's pin in the store", () => {
	it("is kept in the record of pane pins, beside them", () => {
		const { setAgentPinned } = useStore.getState();
		setAgentPinned("local", "a", true);
		setAgentPinned("office", "b", true);
		expect(useStore.getState().pinnedPanes).toEqual({
			"desk:term:1": true,
			[agentPinKey("local", "a")]: true,
			[agentPinKey("office", "b")]: true,
		});
		setAgentPinned("local", "a", false);
		expect(pinnedAgents(useStore.getState().pinnedPanes)).toEqual([
			{ profile: "office", agentId: "b" },
		]);
	});

	it("changes nothing when the agent already is as asked", () => {
		const { setAgentPinned } = useStore.getState();
		setAgentPinned("local", "a", true);
		const pinned = useStore.getState().pinnedPanes;
		setAgentPinned("local", "a", true);
		setAgentPinned("office", "a", false);
		expect(useStore.getState().pinnedPanes).toBe(pinned);
	});

	it("takes the pin of an agent's pane at each load, and leaves other panes' pins", async () => {
		const kept = normalizePersistedState({
			spaces: [{ id: "desk", name: "Main" }],
			agents: [agentFixture({ id: "a" })],
			layouts: {
				desk: {
					panels: {
						"agent:a": {
							id: "agent:a",
							contentComponent: "agent",
							params: { agentRef: { agentId: "a" } },
						},
						"term:1": { id: "term:1", contentComponent: "terminal" },
					},
				},
			},
			// As an app from before agent pins keeps them.
			pinnedPanes: { "desk:agent:a": true, "desk:term:1": true },
		});
		await durableAppStorage.flush();
		await durableAppStorage.transact(DURABLE_APP_STORE_NAME, () => ({
			value: { state: kept, version: PERSIST_VERSION },
			result: undefined,
		}));

		await rehydrateAppStoreFromDurableStorage();
		const loaded = useStore.getState().pinnedPanes;
		expect(loaded).toEqual({
			"desk:term:1": true,
			[agentPinKey("local", "a")]: true,
		});

		// The same step every time: a second load changes nothing.
		await durableAppStorage.flush();
		await rehydrateAppStoreFromDurableStorage();
		expect(useStore.getState().pinnedPanes).toEqual(loaded);
	});

	it("places and reorders pinned agents, keeps newly pinned agents last, and persists order across restart (#5685)", async () => {
		const { setAgentPinned, placeAgentPin } = useStore.getState();
		setAgentPinned("local", "a", true);
		setAgentPinned("local", "b", true);
		setAgentPinned("office", "c", true);

		placeAgentPin("office", "c", { profile: "local", agentId: "a", position: "before" });
		expect(pinnedAgents(useStore.getState().pinnedPanes)).toEqual([
			{ profile: "office", agentId: "c" },
			{ profile: "local", agentId: "a" },
			{ profile: "local", agentId: "b" },
		]);

		// Dragging an unpinned agent into the middle pins it at that exact place.
		placeAgentPin("local", "d", { profile: "local", agentId: "b", position: "before" });
		expect(pinnedAgents(useStore.getState().pinnedPanes)).toEqual([
			{ profile: "office", agentId: "c" },
			{ profile: "local", agentId: "a" },
			{ profile: "local", agentId: "d" },
			{ profile: "local", agentId: "b" },
		]);

		// Newly pinned agents still go last.
		setAgentPinned("local", "e", true);
		expect(pinnedAgents(useStore.getState().pinnedPanes).map(({ agentId }) => agentId)).toEqual([
			"c",
			"a",
			"d",
			"b",
			"e",
		]);

		// Survives flush + rehydrate (restart / cross-window sync).
		await durableAppStorage.flush();
		const rawSaved = localStorage.getItem(DURABLE_APP_STORE_NAME);
		expect(rawSaved).toBeTruthy();
		const persisted = JSON.parse(rawSaved as string) as {
			state: ReturnType<typeof normalizePersistedState>;
			version: number;
		};
		expect(
			pinnedAgents(normalizePersistedState(persisted.state).pinnedPanes).map(
				({ agentId }) => agentId,
			),
		).toEqual(["c", "a", "d", "b", "e"]);

		// Simulate another window holding an older order and rehydrating the saved snapshot.
		useStore.setState({ pinnedPanes: { [agentPinKey("local", "a")]: true } });
		await durableAppStorage.flush();
		await durableAppStorage.transact(DURABLE_APP_STORE_NAME, () => ({
			value: persisted,
			result: undefined,
		}));
		await rehydrateAppStoreFromDurableStorage();
		expect(pinnedAgents(useStore.getState().pinnedPanes)).toEqual([
			{ profile: "office", agentId: "c" },
			{ profile: "local", agentId: "a" },
			{ profile: "local", agentId: "d" },
			{ profile: "local", agentId: "b" },
			{ profile: "local", agentId: "e" },
		]);
	});
});
