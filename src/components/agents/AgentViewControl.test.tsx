// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentViewControl } from "@/components/agents/AgentViewControl";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import type { AgentRuntimeAtRestRequest } from "@/lib/agents/agentRuntimeTransitionAction";
import {
	localNativeAgentViewPort,
	setNativeAgentView,
	useWaitingChatMove,
	waitingChatMove,
} from "@/lib/agents/chatHandoverRuntime";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({ atRest: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", () => ({
	transitionAgentRuntimeAtRest: (...args: unknown[]) => mocks.atRest(...args),
}));

const AGENT_ID = "agent-claude";
const MOVE: AgentRuntimeAtRestV1 = {
	changeId: "change-1",
	askedRevision: 7,
	choice: { interactionProfile: "structured_protocol" },
	askedAtMs: 1_000,
	deadlineMs: 2_000,
};

function sourceBusy(revision = 7) {
	const code = "agent_runtime_source_busy";
	return new DureAgentRuntimeSourceActiveError(
		new DureBackendRequestError(code, "busy", {
			schemaVersion: 1,
			kind: "invalid",
			code,
			message: "busy",
		} as never),
		revision,
	);
}

/** The agent's backend, as the one request reaches it: a working agent's
 * move waits in its row and shows on the agent's record; a part taken out,
 * an agent at rest and **Apply now** leave nothing waiting. */
function backend(working: boolean) {
	mocks.atRest.mockImplementation(
		async ({ edit, now }: AgentRuntimeAtRestRequest) => {
			const waits = working && edit.chat === true && !now;
			useStore.setState((state) => ({
				agents: state.agents.map((agent) =>
					agent.id === AGENT_ID
						? { ...agent, atRest: waits ? MOVE : undefined }
						: agent,
				),
			}));
			return waits
				? { kind: "waits", atRest: MOVE }
				: { kind: "applied", result: {} };
		},
	);
}

type ViewChange = (view: "terminal" | "conversation") => void;

function Harness({
	onViewChange = (view) => setNativeAgentView(AGENT_ID, view),
}: {
	onViewChange?: ViewChange;
}) {
	const agent = useStore((state) =>
		state.agents.find((candidate) => candidate.id === AGENT_ID),
	);
	return agent ? <Control agent={agent} onViewChange={onViewChange} /> : null;
}

/** The control as the pane's toolbar and the Work side wire it. */
function Control({
	agent,
	onViewChange,
}: {
	agent: Agent;
	onViewChange: ViewChange;
}) {
	return (
		<AgentViewControl
			agentId={AGENT_ID}
			view={agent.nativeView ?? "terminal"}
			pending={useWaitingChatMove(agent)}
			conversationOffered
			conversationAvailable
			chatAvailable
			port={{
				...localNativeAgentViewPort({ agentId: AGENT_ID }),
				setView: async (view) => onViewChange(view),
			}}
		/>
	);
}

const trigger = () =>
	screen.getByRole("button", { name: t("agents.runtime.viewLabel") });
function openMenu() {
	fireEvent.pointerDown(trigger(), {
		button: 0,
		ctrlKey: false,
		pointerType: "mouse",
	});
}
async function chooseChat() {
	openMenu();
	fireEvent.click(
		await screen.findByRole("menuitemradio", {
			name: t("agents.runtime.chatTarget"),
		}),
	);
}
const pending = () =>
	waitingChatMove(
		useStore.getState().agents.find((agent) => agent.id === AGENT_ID),
	);
const asked = () =>
	mocks.atRest.mock.calls.map(([request]) => request as AgentRuntimeAtRestRequest);

beforeEach(() => {
	mocks.atRest.mockReset();
	useStore.setState({
		// One test's scheduled prompts are not the next one's.
		sessionAgentRuntimeState: {},
		agents: [
			managedAgentFixture({
				id: AGENT_ID,
				provider: "claude",
				sessionId: "session-claude",
			}),
		],
	});
});
afterEach(cleanup);

describe("AgentViewControl", () => {
	it("offers Terminal, Conversation and Chat in one menu", async () => {
		render(<Harness />);
		openMenu();
		for (const name of [
			t("common.terminal"),
			t("agents.nativeChat.conversation"),
			t("agents.runtime.chatTarget"),
		]) {
			expect(await screen.findByRole("menuitemradio", { name })).toBeTruthy();
		}
	});

	it("shows 'switches when idle' for a busy agent instead of a discard prompt", async () => {
		backend(true);
		render(<Harness />);
		await chooseChat();
		expect(
			(await screen.findByRole("status")).textContent,
		).toBe(t("agents.runtime.switchesWhenIdle"));
		expect(asked()).toEqual([{ agentId: AGENT_ID, edit: { chat: true } }]);
		expect(pending()).toEqual({});
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(trigger().getAttribute("data-view-state")).toBe("pending");
	});

	it("switches an idle agent immediately", async () => {
		backend(false);
		render(<Harness />);
		await chooseChat();
		await waitFor(() =>
			expect(asked()).toEqual([{ agentId: AGENT_ID, edit: { chat: true } }]),
		);
		expect(pending()).toBeUndefined();
		expect(screen.queryByRole("status")).toBeNull();
	});

	// A backend that keeps a change for an agent's rest but not this move
	// answers that the agent is busy (#3902).
	it("says that the agent is busy when its backend keeps no move, and shows nothing waiting", async () => {
		mocks.atRest.mockRejectedValue(sourceBusy());
		render(<Harness />);
		await chooseChat();
		expect(
			await screen.findByText(t("agents.runtime.busyRefusedDetail")),
		).toBeTruthy();
		expect(mocks.atRest).toHaveBeenCalledOnce();
		expect(pending()).toBeUndefined();
		expect(screen.queryByRole("status")).toBeNull();
		expect(trigger().getAttribute("data-view-state")).toBe("terminal");
	});

	// Scheduled prompts hold the move and only the move: the person sees
	// what it waits for, next to the action that applies it now (#4158).
	it("says that a move held by the agent's scheduled prompts waits for them", async () => {
		backend(true);
		useStore.setState({
			sessionAgentRuntimeState: {
				"session-claude": { scheduledOnly: true } as never,
			},
		});
		render(<Harness />);
		await chooseChat();
		const status = await screen.findByRole("status");
		expect(status.textContent).toBe(
			t("agents.runtime.waitsForScheduledPrompts"),
		);
		// It waits, in the colour of the pills' clock: red is only for a move
		// that failed.
		expect(status.className).toContain("text-amber-500");
		expect(status.className).not.toContain("text-destructive");
		openMenu();
		expect(
			await screen.findByText(t("agents.runtime.chatWaitsForScheduledTitle")),
		).toBeTruthy();
		// There may be no turn to stop: the act names what switching now ends,
		// and so does the question before it.
		expect(
			screen.queryByRole("menuitem", {
				name: t("agents.runtime.interruptAndSwitchNow"),
			}),
		).toBeNull();
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.endScheduledAndSwitchNow"),
			}),
		);
		const dialog = await screen.findByRole("dialog");
		expect(
			within(dialog).getByText(t("agents.runtime.chatWaitsForScheduledTitle")),
		).toBeTruthy();
		expect(
			within(dialog).queryByText(t("agents.runtime.discardSourceDescription")),
		).toBeNull();
	});

	it("says why a move ended without applying, and takes a new pick", async () => {
		backend(true);
		useStore.setState((state) => ({
			agents: state.agents.map((agent) => ({
				...agent,
				atRest: { ...MOVE, cause: "deadline_passed" },
			})),
		}));
		render(<Harness />);
		expect(screen.getByRole("status").textContent).toBe(
			t("agents.runtime.scheduledSwitchFailedStatus"),
		);
		expect(screen.getByRole("status").className).toContain("text-destructive");
		expect(trigger().getAttribute("data-view-state")).toBe("error");

		openMenu();
		expect(
			await screen.findByText(
				t("agents.runtime.scheduledSwitchFailed", {
					error: t("agents.runtime.waitRanOut"),
				}),
			),
		).toBeTruthy();
		// Nothing is scheduled any more, so no act says it cancels that.
		expect(
			screen.queryByRole("menuitem", {
				name: t("agents.runtime.cancelScheduledSwitch"),
			}),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("menuitemradio", {
				name: t("agents.runtime.chatTarget"),
			}),
		);
		await waitFor(() => expect(pending()).toEqual({}));
		expect(asked()).toEqual([{ agentId: AGENT_ID, edit: { chat: true } }]);
	});

	it("leaves a move that ended by staying in the view the person has", async () => {
		backend(true);
		useStore.setState((state) => ({
			agents: state.agents.map((agent) => ({
				...agent,
				atRest: { ...MOVE, cause: "deadline_passed" },
			})),
		}));
		render(<Harness />);
		openMenu();
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.stayInView", { view: t("common.terminal") }),
			}),
		);
		await waitFor(() => expect(pending()).toBeUndefined());
		expect(asked()).toEqual([{ agentId: AGENT_ID, edit: { chat: "drop" } }]);
	});

	// The agent's scheduled prompts held the move until its deadline: no turn
	// runs, so the act names what switching now ends, as while it waited.
	it("offers to end the scheduled prompts of a move that ended while they held it", async () => {
		backend(true);
		useStore.setState((state) => ({
			sessionAgentRuntimeState: {
				"session-claude": { scheduledOnly: true } as never,
			},
			agents: state.agents.map((agent) => ({
				...agent,
				atRest: { ...MOVE, cause: "deadline_passed" },
			})),
		}));
		render(<Harness />);
		expect(screen.getByRole("status").className).toContain("text-destructive");
		openMenu();
		const endScheduled = await screen.findByRole("menuitem", {
			name: t("agents.runtime.endScheduledAndSwitchNow"),
		});
		expect(
			screen.queryByRole("menuitem", {
				name: t("agents.runtime.interruptAndSwitchNow"),
			}),
		).toBeNull();
		fireEvent.click(endScheduled);
		const dialog = await screen.findByRole("dialog");
		expect(
			within(dialog).getByText(t("agents.runtime.chatWaitsForScheduledTitle")),
		).toBeTruthy();
		expect(
			within(dialog).queryByText(t("agents.runtime.discardSourceDescription")),
		).toBeNull();
	});

	it("cancels a scheduled switch, or stops the turn only after an explicit confirmation", async () => {
		backend(true);
		render(<Harness />);
		await chooseChat();
		await screen.findByRole("status");

		openMenu();
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.interruptAndSwitchNow"),
			}),
		);
		const dialog = await screen.findByRole("dialog");
		expect(mocks.atRest).toHaveBeenCalledTimes(1);
		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", {
					name: t("agents.runtime.discardSourceAction"),
				}),
			);
		});
		expect(asked()).toEqual([
			{ agentId: AGENT_ID, edit: { chat: true } },
			{ agentId: AGENT_ID, edit: { chat: true }, now: true },
		]);
		await waitFor(() => expect(dialog.isConnected).toBe(false));
		expect(pending()).toBeUndefined();
	});

	it("drops a scheduled switch when the user picks a terminal view again", async () => {
		backend(true);
		const onViewChange = vi.fn();
		render(<Harness onViewChange={onViewChange} />);
		await chooseChat();
		await screen.findByRole("status");
		openMenu();
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.cancelScheduledSwitch"),
			}),
		);
		await waitFor(() => expect(pending()).toBeUndefined());
		expect(asked()[asked().length - 1]).toEqual({
			agentId: AGENT_ID,
			edit: { chat: "drop" },
		});

		await chooseChat();
		await waitFor(() => expect(pending()).toEqual({}));
		openMenu();
		fireEvent.click(
			await screen.findByRole("menuitemradio", {
				name: t("agents.nativeChat.conversation"),
			}),
		);
		await waitFor(() => expect(pending()).toBeUndefined());
		await waitFor(() =>
			expect(onViewChange).toHaveBeenCalledWith("conversation"),
		);
	});
});
