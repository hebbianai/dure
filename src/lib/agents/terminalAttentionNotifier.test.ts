import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	getDockview: vi.fn(),
	mountedDockviewEntries: vi.fn(() => [] as unknown[]),
	pushAgentNotification: vi.fn(async () => undefined),
	systemNotify: vi.fn(async (..._args: unknown[]) => ({ accepted: true })),
	systemWithdraw: vi.fn(async (..._args: unknown[]) => undefined),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/settings/notify", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/settings/notify")>()),
	systemNotify: mocks.systemNotify,
	systemWithdraw: mocks.systemWithdraw,
}));
vi.mock("@/lib/ipc/notifications", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/notifications")>()),
	pushAgentNotification: mocks.pushAgentNotification,
}));
vi.mock("@/lib/workspace/dock/dockRegistry", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/workspace/dock/dockRegistry")
	>()),
	getDockview: mocks.getDockview,
	mountedDockviewEntries: mocks.mountedDockviewEntries,
}));

import { notifyTerminalEvent } from "@/lib/agents/agentAttentionNotifier";
import { installTerminalAttentionNotifier } from "@/lib/agents/terminalAttentionNotifier";
import { setLang } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const SESSION = "shell-a";
const PANE = "term:shell-a";

const runtime = (
	revision: number,
	attention: HmuxAgentRuntimeState["attention"],
	attentionId?: string,
): HmuxAgentRuntimeState => ({
	terminalEpoch: "epoch-a",
	revision: String(revision),
	observedThroughOutputSeq: "1",
	lifecycle: "running",
	activity: "waiting",
	attention,
	source: "process_lifecycle",
	...(attentionId ? { attentionId } : {}),
});

function mountPane() {
	const params = { sessionId: SESSION, cwd: "/work/api" };
	const panel = {
		id: PANE,
		params,
		api: {
			component: "terminal",
			getParameters: () => params,
			isActive: true,
			isVisible: true,
		},
	};
	const api = {
		panels: [panel],
		getPanel: (id: string) => (id === PANE ? panel : undefined),
	};
	mocks.getDockview.mockReturnValue(api);
	mocks.mountedDockviewEntries.mockReturnValue([["space-a", api]]);
}

let stop: () => void;
let follow: ReturnType<
	ReturnType<typeof useStore.getState>["beginSessionAgentRuntimeObservation"]
>;

beforeEach(() => {
	vi.clearAllMocks();
	setLang("en");
	vi.stubGlobal("document", { hasFocus: () => true });
	mountPane();
	useStore.setState({
		activeSpaceId: "space-a",
		agents: [],
		layouts: {},
		sessionAgent: { [SESSION]: "codex" },
		sessionAgentRuntimeState: {},
		sessionAgentRuntimeObservers: {},
		sessionCwd: {},
	});
	useWindowSidebarStore.getState().setTab("work");
	stop = installTerminalAttentionNotifier();
	follow = useStore.getState().beginSessionAgentRuntimeObservation(SESSION);
});

afterEach(() => {
	stop();
	vi.unstubAllGlobals();
});

describe("a free terminal whose program needs the person", () => {
	it("alerts while Work is in front, and a click opens its pane", () => {
		follow.publish(runtime(1, "none"));
		expect(mocks.systemNotify).not.toHaveBeenCalled();
		follow.publish(runtime(2, "approval_required", "ask-1"));
		expect(mocks.systemNotify.mock.calls).toEqual([
			[
				"Codex · api",
				"Approval is required before the agent can continue.",
				{
					eventId: "hmux:shell-a:epoch-a:attention:ask-1",
					target: {
						kind: "pane",
						desktopId: "space-a",
						panelId: PANE,
						windowLabel: "main",
					},
				},
			],
		]);
		// Phones do not list a free terminal.
		expect(mocks.pushAgentNotification).not.toHaveBeenCalled();
	});

	it("tells one wait once, also when its connection is made again", () => {
		follow.publish(runtime(1, "input_required", "ask-1"));
		follow.dispose();
		const again = useStore
			.getState()
			.beginSessionAgentRuntimeObservation(SESSION);
		again.publish(runtime(1, "input_required", "ask-1"));
		expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
		again.publish(runtime(2, "none"));
		again.publish(runtime(3, "input_required", "ask-2"));
		expect(mocks.systemNotify).toHaveBeenCalledTimes(2);
	});

	it("stays quiet while the person sees the pane", () => {
		useWindowSidebarStore.getState().setTab("spaces");
		follow.publish(runtime(1, "input_required", "ask-1"));
		expect(mocks.systemNotify).not.toHaveBeenCalled();
	});

	it("leaves a registered agent's session to the agent's own alert", () => {
		useStore.setState({ agents: [agentFixture({ sessionId: SESSION })] });
		follow.publish(runtime(1, "input_required", "ask-1"));
		expect(mocks.systemNotify).not.toHaveBeenCalled();
	});

	it("tells an end under the switch for ended sessions, by its folder", async () => {
		useStore.setState({ sessionAgent: {} });
		const end = () => notifyTerminalEvent(SESSION, "exited", "Ended", "end-a");
		const prefs = useStore.getState().notifyPrefs;
		useStore.setState({ notifyPrefs: { ...prefs, agentExited: false } });
		await end();
		expect(mocks.systemNotify).not.toHaveBeenCalled();
		useStore.setState({ notifyPrefs: { ...prefs, agentExited: true } });
		await end();
		expect(mocks.systemNotify).toHaveBeenCalledWith(
			"Terminal · api",
			"Ended",
			expect.objectContaining({ eventId: "end-a" }),
		);
		useStore.setState({ notifyPrefs: prefs });
	});

	it("tells nothing for a session no pane shows", () => {
		mocks.mountedDockviewEntries.mockReturnValue([]);
		follow.publish(runtime(1, "input_required", "ask-1"));
		expect(mocks.systemNotify).not.toHaveBeenCalled();
	});

	it("withdraws a free terminal alert once its request settles, and keeps it while unobserved", async () => {
		follow.publish(runtime(1, "approval_required", "ask-1"));
		await Promise.resolve();
		expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
		expect(mocks.systemWithdraw).not.toHaveBeenCalled();

		// Losing observation leaves state unknown and keeps the alert.
		follow.dispose();
		expect(mocks.systemWithdraw).not.toHaveBeenCalled();

		// Re-observing the settled request withdraws it by its exact event id.
		const again = useStore
			.getState()
			.beginSessionAgentRuntimeObservation(SESSION);
		again.publish(runtime(2, "none"));
		expect(mocks.systemWithdraw).toHaveBeenCalledTimes(1);
		expect(mocks.systemWithdraw).toHaveBeenCalledWith([
			"hmux:shell-a:epoch-a:attention:ask-1",
		]);
		again.dispose();
	});

	it("does not emit withdrawal when a suppressed free-terminal alert settles", async () => {
		useWindowSidebarStore.getState().setTab("spaces");
		follow.publish(runtime(1, "approval_required", "ask-visible"));
		expect(mocks.systemNotify).not.toHaveBeenCalled();
		follow.publish(runtime(2, "none"));
		await Promise.resolve();
		expect(mocks.systemWithdraw).not.toHaveBeenCalled();
	});
});
