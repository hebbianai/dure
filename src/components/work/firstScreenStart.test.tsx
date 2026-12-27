// @vitest-environment jsdom
// The first screen while this computer's backend starts (#4418): Work's list
// and conversation with its message box, over a native app whose requests join
// the start, as the real one's do.
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const native = vi.hoisted(() => ({
	/** What a request of the backend comes to now; pending while it starts. */
	settled: Promise.resolve() as Promise<void>,
	refuses: false,
	inspected: undefined as unknown,
	requests: 0,
	invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<object>()),
	invoke: native.invoke,
}));
vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAgentRuntime")>()),
	createDureAgentRuntimeClient: () => ({
		inspect: async () => {
			native.requests += 1;
			await native.settled;
			if (native.refuses) throw new Error("refused");
			return native.inspected;
		},
	}),
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import { directConversations } from "@/lib/team/direct/appDirectConversations";

const agent = managedAgentFixture({
	id: "agent-1",
	name: "release-notes",
	displayName: "Release notes",
	nativeView: "conversation",
	runtimeBinding: managedBindingFixture({
		backendProfileId: "local",
		conversationIdentity: {
			...stopFenceFixture(),
			schemaVersion: 1,
			sessionId: "session-1",
			workspaceId: "workspace-1",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "codex",
			conversationId: "conversation-1",
		},
	}),
	conversationId: "conversation-1",
});
const NOT_STARTED = { code: "backend_reconcile_failed", message: "not started yet" };
const initial = useStore.getState();

/** The native app: tells the windows how the start goes, and settles what
 * waits for it. */
function backendStart() {
	let settle = { up: () => {}, failed: () => {} };
	const wait = () => {
		native.settled = new Promise<void>((resolve, reject) => {
			settle = { up: resolve, failed: () => reject(NOT_STARTED) };
		});
		native.settled.catch(() => {});
	};
	const tell = (start: "starting" | "up" | "failed") =>
		act(async () => {
			usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } });
			if (start === "starting") wait();
			else {
				settle[start]();
				native.settled = start === "up" ? Promise.resolve() : Promise.reject(NOT_STARTED);
				native.settled.catch(() => {});
			}
			await vi.advanceTimersByTimeAsync(0);
		});
	return tell;
}

/** Everything on the screen that looks like a failure. */
const failures = () => [
	...screen.queryAllByRole("alert").map((alert) => alert.textContent),
	...screen.queryAllByRole("button", { name: t("common.retry") }).map(() => "Try again"),
	...document.querySelectorAll(".text-destructive, .text-status-danger"),
	...[
		t("agents.quickDispatch.unreachableHere"),
		t("work.conversation.notRead"),
		t("work.list.empty"),
		t("agents.display.exited"),
	].filter((words) => document.body.textContent?.includes(words)),
];

const shown = () => document.body.textContent ?? "";

function open(agents = [agent]) {
	useStore.setState({ agents });
	return render(
		<TooltipProvider>
			<WorkConversationList />
			<WorkMain />
		</TooltipProvider>,
	);
}

beforeEach(() => {
	vi.useFakeTimers();
	native.refuses = false;
	native.requests = 0;
	const route = testDureBackendRouteAuthority("dure-local", "generation-1");
	native.inspected = {
		state: "stable",
		backend: route.backend,
		backendProfileId: "local",
		routeAuthority: { ...route, profileId: "local" },
		agentId: agent.id,
		selectionRevision: 2,
		providerId: "codex",
		executionProfile: { kind: "provider_default" },
		providerConversationRef: "conversation-1",
		interactionProfile: "native_cli",
		sessionId: "session-1",
		workspaceId: "workspace-1",
		launchIdempotencyKey: "launch-1",
		stopFence: stopFenceFixture(),
		launchSelection: { model: "gpt-5.6-sol", effort: "high", permissionMode: "auto_edit" },
	};
	native.invoke.mockImplementation(async (command: string, args?: { operation?: string }) => {
		if (command === "dure_backend_profiles")
			return {
				schemaVersion: 1,
				profiles: [
					{
						id: "local", default: true, kind: "local",
						target: { source: "local", hostId: "local" },
						missingCapabilities: [], protocolSupported: true,
					},
				],
			};
		if (command === "read_provider_conversation_transcript")
			return {
				schemaVersion: 1, provider: "codex", conversationId: "conversation-1", historyComplete: true,
				finalResponse: "The notes are ready.",
				entries: [{ role: "agent", text: "The notes are ready." }],
			};
		if (command === "read_agent_background_work")
			return { items: [], counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 }, truncated: false };
		if (command === "hub_personal") {
			await native.settled;
			if (args?.operation === "status")
				return { schemaVersion: 1, personal: { on: true, features: ["kept_notices.v1", "conversations.recent.v1"] } };
			return new Promise(() => {});
		}
		throw new Error(`${command} is not in this test`);
	});
	useWorkConversationStore.setState(useWorkConversationStore.getInitialState(), true);
	const epoch = stopFenceFixture().terminalEpoch;
	useStore.setState({
		projects: [{ id: agent.projectId, name: "dure", path: "/repo", kind: "local", isRepo: true }],
		sessionAgentRuntimeState: {
			"session-1": {
				terminalEpoch: epoch, revision: "1", observedThroughOutputSeq: "1", source: "provider_event",
				lifecycle: "running", activity: "waiting", attention: "none", turnCompletedCount: "1",
			},
		},
	} as never);
	useAgentAttention.setState({ displayStates: { [agent.id]: "waiting" } });
	useWorkConversationStore.getState().select("local\nagent-1");
});
afterEach(() => {
	cleanup();
	directConversations().setSources([]);
	useStore.setState(initial, true);
	useWorkNewStore.setState(useWorkNewStore.getInitialState(), true);
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND });
	vi.useRealTimers();
});

const MODEL = "gpt-5.6-sol";
/** Whether the message box offers a choice of models. */
const offersChoice = () =>
	!(screen.getByRole("combobox", { name: new RegExp(`^${t("agents.chat.modelLabel")}`) }) as HTMLButtonElement).disabled;

it("shows no failure while the backend takes 30 s to answer, then the right values by itself", async () => {
	const tell = backendStart();
	await tell("starting");
	open();
	for (let second = 0; second < 30; second += 1) {
		await act(() => vi.advanceTimersByTimeAsync(1_000));
		expect(failures(), `after ${second + 1} s`).toEqual([]);
		expect(shown()).toContain("Release notes");
	}
	expect(shown()).not.toContain(MODEL);
	// Nobody chooses against values that nobody read.
	expect(offersChoice()).toBe(false);
	await tell("up");
	expect(shown()).toContain(MODEL);
	expect(offersChoice()).toBe(true);
	expect(failures()).toEqual([]);
});

it("reads a list it knows nothing of, and never calls it empty before it was read", async () => {
	const tell = backendStart();
	await tell("starting");
	open([]);
	await act(() => vi.advanceTimersByTimeAsync(30_000));
	expect(failures()).toEqual([]);
	expect(shown()).toContain(t("work.conversation.reading"));
	await tell("up");
	expect(shown()).toContain(t("work.list.empty"));
});

it("shows the error with Try again once a backend that answers refuses", async () => {
	const tell = backendStart();
	await tell("starting");
	native.refuses = true;
	open();
	await act(() => vi.advanceTimersByTimeAsync(5_000));
	expect(failures()).toEqual([]);
	await tell("up");
	// The reads try a few times more before they give up.
	await act(() => vi.advanceTimersByTimeAsync(10_000));
	expect(screen.getAllByRole("button", { name: t("common.retry") }).length).toBeGreaterThan(0);
	expect(shown()).toContain(t("agents.runtime.launchSelectionUnavailable"));
	// It answered: nothing asks again by itself.
	const asked = native.requests;
	await act(() => vi.advanceTimersByTimeAsync(30_000));
	expect(native.requests).toBe(asked);
});

it("shows the error once the start failed, and heals when a later attempt works", async () => {
	const tell = backendStart();
	await tell("starting");
	open();
	await act(() => vi.advanceTimersByTimeAsync(60_000));
	expect(failures()).toEqual([]);
	await tell("failed");
	// The reads try a few times more before they give up.
	await act(() => vi.advanceTimersByTimeAsync(10_000));
	expect(screen.getAllByRole("button", { name: t("common.retry") }).length).toBeGreaterThan(0);
	expect(shown()).toContain(t("agents.runtime.launchSelectionUnavailable"));
	// The values can't be chosen, but they can be asked for again.
	expect(offersChoice()).toBe(false);
	for (const retry of screen.getAllByRole("button", { name: t("common.retry") }))
		expect((retry as HTMLButtonElement).disabled).toBe(false);
	await act(() => vi.advanceTimersByTimeAsync(60_000));
	await tell("up");
	expect(failures()).toEqual([]);
	expect(shown()).toContain(MODEL);
});
