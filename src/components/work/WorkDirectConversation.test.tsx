// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent, Project, Space } from "@/types";

const mocks = vi.hoisted(() => ({
	read: vi.fn(),
	follow: vi.fn(),
	terminal: vi.fn(),
	open: vi.fn(),
	revealAgent: vi.fn(),
}));

vi.mock("@/lib/ipc/conversations", () => ({
	readProviderConversationTranscript: (...args: unknown[]) =>
		mocks.read(...args),
	followProviderConversationTranscript: (...args: unknown[]) =>
		mocks.follow(...args),
	readAgentBackgroundWork: vi.fn().mockResolvedValue({
		items: [],
		counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 },
		truncated: false,
	}),
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: (props: { sessionId: string }) => {
		mocks.terminal(props);
		return <div data-testid="terminal">{props.sessionId}</div>;
	},
}));
vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => <div>{markdown}</div>,
}));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/windows")>()),
	openAgentSessionWindow: (...args: unknown[]) => mocks.open(...args),
}));
vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/nextUpNavigation")>()),
	revealAgent: mocks.revealAgent,
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkMain } from "@/components/work/WorkMain";
import type { WorkRow } from "@/components/work/useWorkConversations";

function agent(id: string, patch: Partial<Agent> = {}) {
	return managedAgentFixture({
		id,
		name: id,
		displayName: `Agent ${id}`,
		provider: "codex",
		projectId: "p-app",
		sessionId: `s-${id}`,
		runtimeBinding: managedBindingFixture({ sessionId: `s-${id}` }),
		...patch,
	});
}

const conversationIdentity = {
	...stopFenceFixture({ terminalEpoch: "epoch-d" }),
	schemaVersion: 1 as const,
	sessionId: "s-d",
	workspaceId: "workspace-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event" as const,
	providerId: "codex" as const,
	conversationId: "conversation-d",
};

const transcript = {
	schemaVersion: 1,
	provider: "codex",
	conversationId: "conversation-d",
	historyComplete: true,
	finalResponse: "Fixed the flaky test",
	entries: [
		{ role: "user", text: "Fix the flaky test" },
		{ role: "agent", text: "Fixed the flaky test" },
	],
};

const idleRuntime: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-d",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	turnCompletedCount: "1",
};

const composerOf = (scope: HTMLElement) =>
	within(scope).getByRole("textbox", {
		name: t("agents.chat.composerLabel"),
	}) as HTMLTextAreaElement;

beforeEach(() => {
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
		function (this: HTMLElement) {
			return this.hasAttribute("data-index") ? 32 : 600;
		},
	);
	useStore.setState({
		agents: [
			agent("d", {
				runtimeBinding: managedBindingFixture({
					sessionId: "s-d",
					conversationIdentity,
				}),
			}),
			agent("solo"),
		],
		activeSpaceId: "space-a",
		spaces: [{ id: "space-a", name: "Main" }] as Space[],
		layouts: {},
		projects: [
			{ id: "p-app", name: "app", path: "/app", kind: "local", isRepo: true },
		] as Project[],
		hmuxSessionMetadata: {},
		sessionActivity: {},
		sessionAgentRuntimeState: { "s-d": idleRuntime },
		chatDrafts: {},
	});
	useAgentAttention.setState({
		...useAgentAttention.getInitialState(),
		displayStates: { d: "waiting", solo: "waiting" },
	});
	useWindowSidebarStore.getState().setTab("work");
	useWorkConversationStore.setState({ selected: null, opening: null, all: false });
	useWorkSideStore.setState({ byRow: new Map() });
	mocks.read.mockReset().mockResolvedValue(transcript);
	mocks.follow.mockReset().mockResolvedValue(() => {});
	mocks.terminal.mockReset();
	mocks.open.mockReset();
	mocks.revealAgent.mockReset();
});

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	useWorkConversationStore.setState({ selected: null, opening: null, all: false });
	useWorkSideStore.setState({ byRow: new Map() });
});

it("opens the current agent's pane from the conversation head only when the app knows the agent", () => {
	const app = agent("solo");
	const row: WorkRow = {
		key: "local\nsolo",
		waits: false,
		agent: {
			app,
			id: app.id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
		},
		direct: {
			key: "local\ndm",
			conversation: "dm",
			kind: "dm",
			with: [{ principal: "p", kind: "agent", agentId: app.id }],
			newest: { seq: 1, atMs: 1, author: "p", text: "Ready", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			source: { profile: "local" },
			notSent: false,
		},
	};
	const { rerender } = render(<WorkDirectConversation row={row} />);
	const open = { name: t("work.conversation.openPane") };
	fireEvent.click(screen.getByRole("button", open));
	expect(mocks.revealAgent).toHaveBeenCalledExactlyOnceWith(app.id);
	expect(
		screen.getByRole("button", { name: t("work.conversation.showWork") }),
	).toBeTruthy();

	rerender(<WorkDirectConversation row={{ ...row, agent: undefined }} />);
	expect(screen.queryByRole("button", open)).toBeNull();
});

describe("the Work screen, for an agent that never wrote to the person", () => {
	beforeEach(() => {
		useWorkConversationStore.setState({ selected: "local\nd", all: false });
	});

	it("shows the agent's work with its timeline and a place to write, not an empty page", async () => {
		render(<WorkMain />);
		const work = document.querySelector<HTMLElement>(
			'[data-work-agent="d"]',
		) as HTMLElement;
		expect(work).toBeTruthy();
		const conversation = within(work).getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(
			await within(conversation).findByText("Fix the flaky test"),
		).toBeTruthy();
		expect(composerOf(conversation)).toBeTruthy();
		// Its work is what shows: no second head with a way to show it.
		expect(
			screen.queryByRole("button", { name: t("work.conversation.showWork") }),
		).toBeNull();
		expect(
			screen.queryByText(t("work.conversation.nothingYet")),
		).toBeNull();
	});

	it("shows the agent's terminal, without the composer, where its conversation has nothing to show yet", async () => {
		mocks.read.mockResolvedValue({ ...transcript, finalResponse: null, entries: [] });
		render(<WorkMain />);
		const work = document.querySelector<HTMLElement>(
			'[data-work-agent="d"]',
		) as HTMLElement;
		const [d] = useStore.getState().agents;
		// The conversation was read, and the read came to nothing.
		await waitFor(() =>
			expect(
				nativeTranscriptReads.snapshot(nativeAgentChatOwnerKey(d)),
			).toBeDefined(),
		);
		expect(within(work).getByTestId("terminal").textContent).toBe("s-d");
		expect(
			within(work).queryByRole("textbox", {
				name: t("agents.chat.composerLabel"),
			}),
		).toBeNull();
	});

	it("shares the title menu pin with the agent and its Work list row", () => {
		const agy = agent("agy", { provider: "antigravity" });
		useStore.setState({
			agents: [...useStore.getState().agents, agy],
			pinnedPanes: {},
		});
		useWorkConversationStore.setState({ selected: "local\nagy", all: true });
		render(
			<>
				<WorkConversationList />
				<WorkMain />
			</>,
		);
		const title = within(
			screen.getByRole("heading", { name: "Agent agy" }),
		).getByRole("button");
		fireEvent.keyDown(title, { key: "Enter" });
		fireEvent.click(
			screen.getByRole("menuitem", { name: t("workspace.pane.pin") }),
		);
		// Its row stands under the list's Pinned heading, which is its pin there.
		const pinnedGroup = () =>
			[
				...document.querySelectorAll<HTMLElement>('[data-slot="work-group"]'),
			].find(
				(group) =>
					group.querySelector("h3")?.textContent === t("spaces.pane.pinned"),
			);
		expect(pinnedGroup()?.textContent).toContain("Agent agy");
		fireEvent.keyDown(title, { key: "Enter" });
		fireEvent.click(
			screen.getByRole("menuitem", { name: t("workspace.pane.unpin") }),
		);
		expect(pinnedGroup()).toBeUndefined();
	});

	it("gives an agent whose provider shows no box here a box to write to it first (#3111)", () => {
		useStore.setState({
			agents: [
				...useStore.getState().agents,
				agent("agy", { provider: "antigravity" }),
			],
		});
		useWorkConversationStore.setState({ selected: "local\nagy", all: false });
		render(<WorkMain />);
		expect(screen.getByText(t("work.conversation.nothingYet"))).toBeTruthy();
		expect(mocks.terminal).not.toHaveBeenCalled();
		expect(
			screen.getByPlaceholderText(
				t("team.composer.placeholder", { name: "Agent agy" }),
			),
		).toBeTruthy();
		// Its work is a click away, beside the conversation.
		fireEvent.click(
			screen.getByRole("button", { name: t("work.conversation.showWork") }),
		);
		expect(screen.getByTestId("terminal").textContent).toBe("s-agy");
		expect(mocks.open).not.toHaveBeenCalled();
		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		fireEvent.click(
			within(aside).getByRole("button", { name: t("common.close") }),
		);
		expect(screen.queryByTestId("terminal")).toBeNull();
	});
});
