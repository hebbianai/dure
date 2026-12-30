// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useAgentProjectMoveRequest } from "@/lib/agents/agentProjectMoveRequest";
import { t } from "@/lib/i18n";
import { NONE_OPEN } from "@/lib/work/openConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	refusal: vi.fn(),
	prepare: vi.fn(),
	list: vi.fn(),
	launch: vi.fn(),
	recover: vi.fn(),
	toast: vi.fn(),
	directs: [] as unknown[],
}));
vi.mock("@/lib/agents/agentProjectMoveRefusalRead", () => ({ readAgentProjectMoveRefusal: mocks.refusal }));
vi.mock("@/lib/agents/agentProjectMove", () => ({ prepareAgentProjectMove: mocks.prepare }));
vi.mock("@/lib/agents/agentConversationList", () => ({ listAgentConversations: mocks.list }));
vi.mock("@/lib/sessions/managed/managedConversationLaunch", async (original) => ({
	...(await original<typeof import("@/lib/sessions/managed/managedConversationLaunch")>()),
	launchManagedConversationTargetInSibling: mocks.launch,
	recoverExitedManagedConversationPane: mocks.recover,
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: mocks.toast,
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({ getState: () => ({ rows: mocks.directs }) }),
}));
vi.mock("@/lib/agents/agentInstalls", () => ({ useAvailableProviders: () => [], useVisibleProviders: () => [] }));

import { AgentProjectMoveDialogHost } from "@/components/agents/AgentProjectMove";
import { AgentGoalBar } from "@/components/agents/chat/AgentGoalBar";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { WorkConversationTitle } from "@/components/work/WorkRowMenu";

const project: Project = { id: "project-1", name: "dure", kind: "local", path: "/repo", isRepo: true };
/** One of the app's agents that no pane shows: nothing here has a layout. */
const agent = managedAgentFixture({ id: "mine", provider: "claude", projectId: project.id, conversationId: "now" });
const rowOf = (app: Agent) =>
	({
		key: `local\n${app.id}`,
		waits: false,
		atMs: 1,
		agent: { id: app.id, profile: "local", managed: false, leads: false, needsPerson: false, session: "live", app },
	}) as WorkRow;

/** What the person and an agent wrote to each other, as the list has it. */
const written = (agentId: string) => ({
	key: agentId,
	conversation: agentId,
	kind: "dm",
	with: [{ principal: "agent", kind: "agent", agentId, name: "Docs" }],
	source: { profile: "local" },
});

const HISTORY = "panels.agent.toolbar.control.conversationHistory";
const MOVE = "agents.projectMove.title";

const titleIn = (column: string, app: Agent) => (
	<>
		<WorkConversationTitle key={column} row={rowOf(app)} name="Docs" />
		<AgentProjectMoveDialogHost />
	</>
);
function openMenu(app: Agent = agent) {
	useStore.setState({ agents: [app], projects: [project] });
	const { rerender } = render(titleIn("before", app));
	fireEvent.keyDown(screen.getByRole("button", { name: "Docs" }), { key: "Enter" });
	return {
		remountColumn: () => rerender(titleIn("after", app)),
		show: (next: Agent) => rerender(titleIn("before", next)),
	};
}
async function openHistory(app?: Agent) {
	openMenu(app);
	fireEvent.click(screen.getByRole("menuitem", { name: t(HISTORY) }));
	return screen.findByRole("menuitem", { name: /Earlier/ });
}

beforeEach(() => {
	mocks.refusal.mockResolvedValue(null);
	mocks.list.mockResolvedValue([
		{ id: "now", title: "Current", mtime: 2 },
		{ id: "before", title: "Earlier", mtime: 1 },
	]);
	mocks.prepare.mockResolvedValue({ projects: [{ id: "new", displayName: "New" }], complete: true });
	const columns = ["other", "local\nmine"];
	useWorkConversationStore.setState({ columns, selected: "local\nmine" });
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	mocks.directs = [];
	useWorkConversationStore.setState(NONE_OPEN);
	useWorkSideStore.setState({ byRow: new Map() });
	useAgentAttention.setState({ displayStates: {} });
	useStore.setState({ agents: [], projects: [] });
	useAgentProjectMoveRequest.setState({ agentId: null });
});

it("opens Set goal in the Work composer without changing the pane showing the same agent", async () => {
	const pane = chatComposerSessionFixture(agent.provider);
	const conversation = chatComposerSessionFixture(agent.provider);
	render(<AgentGoalBar session={pane} menuId="an-open-pane" />);
	render(<AgentGoalBar session={conversation} menuId={`work:${agent.id}`} />);
	openMenu();
	fireEvent.click(screen.getByRole("menuitem", { name: t("agents.goal.set") }));
	fireEvent.change(await screen.findByRole("textbox", { name: t("agents.goal.objective") }), {
		target: { value: "Check the build" },
	});
	fireEvent.click(screen.getByRole("button", { name: t("agents.goal.save") }));
	await waitFor(() => expect(conversation.putGoal).toHaveBeenCalledOnce());
	expect(pane.putGoal).not.toHaveBeenCalled();
});

describe("a Work title's Move to another project (#4172)", () => {
	it("runs the pane's own move, for an agent without a pane", async () => {
		openMenu();
		fireEvent.click(screen.getByRole("menuitem", { name: t(MOVE) }));
		expect((await screen.findByRole("dialog", { name: t(MOVE) })).textContent).toContain(
			t("agents.projectMove.description"),
		);
		await waitFor(() => expect(mocks.prepare).toHaveBeenCalledExactlyOnceWith("mine"));
	});

	it("keeps its dialog when the column is mounted anew, as at the agent's first message", async () => {
		const { remountColumn } = openMenu();
		fireEvent.click(screen.getByRole("menuitem", { name: t(MOVE) }));
		await screen.findByRole("dialog", { name: t(MOVE) });
		remountColumn();
		expect(screen.getByRole("dialog", { name: t(MOVE) })).toBeTruthy();
		await waitFor(() => expect(mocks.prepare).toHaveBeenCalledOnce());
	});

	it("says in the menu why a move can't work, in the pane's words, and opens nothing", async () => {
		mocks.refusal.mockResolvedValue("agent_project_move_provider_version_unsupported");
		openMenu();
		const reason = await screen.findByText(t("agents.projectMove.versionRequired"));
		const entry = reason.closest('[role="menuitem"]') as HTMLElement;
		expect(entry.textContent).toContain(t(MOVE));
		expect(entry.getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(entry);
		expect(mocks.prepare).not.toHaveBeenCalled();
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("isn't there for an agent whose pane doesn't offer it", () => {
		openMenu(agentFixture({ id: "mine", provider: "claude", projectId: project.id }));
		expect(screen.queryByRole("menuitem", { name: t(MOVE) })).toBeNull();
	});
});

describe("a Work title's Conversation history (#4172)", () => {
	it("opens the chosen conversation in the same column, without a pane", async () => {
		mocks.launch.mockResolvedValue(managedAgentFixture({ id: "resumed" }));
		fireEvent.click(await openHistory());
		await waitFor(() =>
			expect(useWorkConversationStore.getState().columns).toEqual(["other", "local\nresumed"]),
		);
		expect(mocks.launch).toHaveBeenCalledExactlyOnceWith({
			sourceAgentId: "mine",
			desktopId: null,
			existingOwner: "return",
			target: { kind: "id", id: "before" },
		});
		expect(useWorkConversationStore.getState().selected).toBe("local\nresumed");
	});

	it("takes an ended agent itself to the conversation, in the column it has", async () => {
		useAgentAttention.setState({ displayStates: { mine: "exited" } });
		mocks.recover.mockResolvedValue("before");
		fireEvent.click(await openHistory());
		await waitFor(() =>
			expect(mocks.recover).toHaveBeenCalledExactlyOnceWith({
				agentId: "mine",
				panelId: "agent:mine",
				target: { kind: "id", id: "before" },
			}),
		);
		expect(mocks.launch).not.toHaveBeenCalled();
		expect(useWorkConversationStore.getState().columns).toEqual(["other", "local\nmine"]);
		// Its column shows the conversation itself: they wrote nothing yet.
		expect(useWorkSideStore.getState().byRow.get("local\nmine")).toBeUndefined();
	});

	it("shows it beside what the person and its agent wrote to each other", async () => {
		mocks.directs = [written("mine"), written("holder")];
		mocks.launch.mockResolvedValue(managedAgentFixture({ id: "holder", provider: "claude" }));
		fireEvent.click(await openHistory());
		const beside = (key: string) => useWorkSideStore.getState().byRow.get(key);
		await waitFor(() => expect(beside("local\nholder")).toMatchObject({ open: true, tab: "work" }));
		expect(beside("local\nmine")).toBeUndefined();
		cleanup();
		useAgentAttention.setState({ displayStates: { mine: "exited" } });
		mocks.recover.mockResolvedValue("before");
		fireEvent.click(await openHistory());
		await waitFor(() => expect(beside("local\nmine")).toMatchObject({ open: true, tab: "work" }));
	});

	it("shows it beside the box for a first message, where the column can't show it", async () => {
		mocks.launch.mockResolvedValue(managedAgentFixture({ id: "resumed", provider: "gemini" }));
		fireEvent.click(await openHistory());
		await waitFor(() =>
			expect(useWorkSideStore.getState().byRow.get("local\nresumed")).toMatchObject({ open: true, tab: "work" }),
		);
	});

	it("reads the conversations again for the agent's next session", async () => {
		const { show } = openMenu();
		fireEvent.click(screen.getByRole("menuitem", { name: t(HISTORY) }));
		await screen.findByRole("menuitem", { name: /Earlier/ });
		expect(mocks.list).toHaveBeenCalledOnce();
		show({ ...agent, runtimeBinding: managedBindingFixture({ sessionId: "next" }) });
		await waitFor(() => expect(mocks.list).toHaveBeenCalledTimes(2));
	});

	it("says why an ended agent couldn't be taken to it", async () => {
		useAgentAttention.setState({ displayStates: { mine: "exited" } });
		mocks.recover.mockRejectedValue(new Error("no login"));
		fireEvent.click(await openHistory());
		await waitFor(() =>
			expect(mocks.toast).toHaveBeenCalledExactlyOnceWith(`${t("terminal.recovery.startFailed")} no login`),
		);
	});

	it("says why a conversation didn't open and leaves the column as it is", async () => {
		mocks.launch.mockRejectedValue(new Error("no room"));
		fireEvent.click(await openHistory());
		await waitFor(() => expect(mocks.toast).toHaveBeenCalledExactlyOnceWith("Error: no room"));
		expect(useWorkConversationStore.getState().columns).toEqual(["other", "local\nmine"]);
	});
});
