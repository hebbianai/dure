import { beforeEach, expect, it } from "vitest";
import {
	beginQuickDispatchIntent,
	readQuickDispatchIntents,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { durableWriteCoordinator } from "@/lib/persistence/durableWriteCoordinator";
import {
	EXITED_MANAGED_AGENT_COMPENSATION_STORAGE_KEY,
	exitedManagedAgentCleanupCompensations,
} from "@/lib/sessions/cleanup/exitedManagedAgentCleanupCompensation";
import { stageCurrentExitedManagedAgentCleanupCompensation } from "@/lib/sessions/cleanup/exitedManagedAgentCleanupCompensationRuntime";
import {
	beginDelegateOnceIntent,
	delegateOnceIntentStorageKey,
	readDelegateOnceIntents,
} from "@/lib/workflows/delegateOnce";
import {
	followedSessionWindowLabel,
	followSessionWindow,
} from "@/lib/workspace/window/agentSessionWindowSource";
import {
	keepOnTopPreferred,
	rememberKeepOnTop,
} from "@/lib/workspace/window/windowKeepOnTop";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { anotherWindowsTurn } from "@/test/anotherWindowsTurn";

const agentOf = (id: string) =>
	agentFixture({
		id,
		name: id,
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			stopFence: stopFenceFixture({ terminalEpoch: `terminal-${id}` }),
		}),
	});

/** Every small list several windows change: how one entry gets in, and which
 * entries are there. */
const lists = {
	"tasks being delegated": {
		key: delegateOnceIntentStorageKey,
		add: (id: string) =>
			beginDelegateOnceIntent({
				contributionId: "dure.core.delegate-once",
				desktopId: "desktop-1",
				coordinator: agentOf(id),
				task: { summary: "Review", instructions: "Review this change." },
				providerId: "codex",
			}),
		has: (id: string) =>
			readDelegateOnceIntents().some(
				({ coordinator }) => coordinator.agentId === id,
			),
	},
	"quick dispatches": {
		key: "dure:quick-dispatch-intents:v1",
		add: (id: string) =>
			beginQuickDispatchIntent({
				promptText: id,
				attachmentPaths: [],
				projectId: "project-1",
				providerId: "claude",
				accountId: null,
				model: null,
				effort: null,
				typedName: null,
			}),
		has: (id: string) =>
			readQuickDispatchIntents().some(({ promptText }) => promptText === id),
	},
	"cleaned-up Agents": {
		key: EXITED_MANAGED_AGENT_COMPENSATION_STORAGE_KEY,
		add: async (id: string) => {
			const { name, projectId, runtimeBinding } = agentOf(id);
			if (runtimeBinding?.runtime !== "hmux_managed_v1") throw new Error();
			const staged = await stageCurrentExitedManagedAgentCleanupCompensation({
				agentId: id,
				agentName: name,
				projectName: projectId,
				binding: runtimeBinding as never,
				sourceState: "exited",
				terminalEpoch: `terminal-${id}`,
			});
			expect(staged).toBe(true);
		},
		has: (id: string) =>
			exitedManagedAgentCleanupCompensations(localStorage).some(
				({ agent }) => agent.id === id,
			),
	},
	"windows that followed a conversation": {
		key: "dure:agent-session-followed-windows",
		add: async (id: string) => {
			followSessionWindow(`win-session-${id}`, `successor-${id}`);
			await durableWriteCoordinator.flush();
		},
		has: (id: string) =>
			followedSessionWindowLabel(`successor-${id}`) === `win-session-${id}`,
	},
	"windows kept on top": {
		key: "dure-window-keep-on-top",
		add: (id: string) => rememberKeepOnTop(localStorage, id, true),
		has: (id: string) => keepOnTopPreferred(localStorage, id),
	},
};

beforeEach(() => {
	localStorage.clear();
	useStore.setState({
		projects: [
			{ id: "project-1", name: "Dure", path: "/repo", kind: "local", isRepo: true },
		],
		agents: [agentOf("here"), agentOf("there")],
		layouts: {},
	});
});

it.each(Object.entries(lists))(
	"keeps what two windows add to the %s at the same moment",
	async (_name, { key, add, has }) => {
		await add("there");
		const savedThere = localStorage.getItem(key);
		expect(savedThere).not.toBeNull();
		localStorage.removeItem(key);

		const turn = await anotherWindowsTurn(key);
		const added = add("here");
		await new Promise((resolve) => setTimeout(resolve));
		localStorage.setItem(key, savedThere ?? "");
		turn.end();
		await added;

		expect([has("there"), has("here")]).toEqual([true, true]);
	},
);
