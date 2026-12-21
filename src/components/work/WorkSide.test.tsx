// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	revealAgent: vi.fn(),
	openAgentUpdate: vi.fn(),
	olderAgents: [] as { agentId: string }[],
	accountSwitcher: vi.fn(),
	conversationProps: vi.fn(),
}));

vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/agents/nextUpNavigation")>();
	return {
		...actual,
		revealAgent: (agentId: string) => mocks.revealAgent(agentId),
	};
});

vi.mock("@/lib/agents/agentUpdateRun", () => ({
	openAgentUpdate: () => mocks.openAgentUpdate(),
}));

vi.mock("@/components/agents/useAgentUpdate", () => ({
	useOlderAgents: () => mocks.olderAgents,
}));

vi.mock("@/components/agents/useAgentAccountSwitch", () => ({
	useAgentAccountSwitch: ({ agent }: { agent: Agent }) => {
		mocks.accountSwitcher(agent.id);
		return {
			switcher: {
				agentId: agent.id,
				provider: agent.provider,
				accounts: [],
				followsGlobal: false,
				accountBusy: false,
				disabled: false,
				disabledTitle: "Account",
				onSwitch: vi.fn(),
				onApplyNow: vi.fn(),
				onCancel: vi.fn(),
			},
			mustShow: false,
			dialog: null,
		};
	},
}));

vi.mock("@/components/agents/AgentCredentialSwitcher", () => ({
	AgentCredentialSwitcher: ({
		agentId,
		variant,
	}: {
		agentId?: string;
		variant?: string;
	}) => (
		<button type="button" data-testid="account-switcher" data-variant={variant}>
			{`account:${agentId}`}
		</button>
	),
}));

vi.mock("@/components/work/WorkBackgroundWork", () => ({
	WorkBackgroundWork: () => null,
}));

vi.mock("@/components/work/WorkConversation", () => ({
	WorkConversation: (props: { agent: Agent; readOnly?: boolean }) => {
		mocks.conversationProps(props);
		return (
			<div data-testid="work-session" data-readonly={String(!!props.readOnly)}>
				{`session:${props.agent.id}`}
			</div>
		);
	},
}));

const project: Project = {
	id: "proj-1",
	name: "dure",
	kind: "local",
	path: "/tmp/dure",
	isRepo: true,
};

const agentA: Agent = {
	id: "agent-a",
	name: "login-fix",
	provider: "claude",
	projectId: project.id,
	sessionId: "session-a",
	sessionKind: "pty",
	worktreePath: "/tmp/dure/.worktrees/login-fix",
	branch: "agent/login-fix",
};

const agentB: Agent = {
	id: "agent-b",
	name: "release-notes",
	provider: "codex",
	projectId: project.id,
	sessionId: "session-b",
	sessionKind: "pty",
	worktreePath: "/tmp/dure/.worktrees/release-notes",
	branch: "agent/release-notes",
};

function directRow(agent: Agent): WorkRow {
	return {
		key: `local\n${agent.id}`,
		waits: false,
		agent: {
			id: agent.id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app: agent,
		},
		direct: {
			key: `local\nc-${agent.id}`,
			conversation: `c-${agent.id}`,
			kind: "dm",
			with: [{ principal: `p-${agent.id}`, kind: "agent", agentId: agent.id, name: agent.name }],
			newest: { seq: 1, atMs: 1000, author: `p-${agent.id}`, text: "Ready", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			source: { profile: "local" },
			notSent: false,
		},
	};
}

function renderConversation(row: WorkRow) {
	return render(
		<TooltipProvider>
			<WorkDirectConversation row={row} />
		</TooltipProvider>,
	);
}

describe("WorkSide right panel", () => {
	beforeEach(() => {
		mocks.revealAgent.mockReset();
		mocks.openAgentUpdate.mockReset();
		mocks.olderAgents = [];
		mocks.accountSwitcher.mockReset();
		mocks.conversationProps.mockReset();
		useWorkSideStore.setState({ byRow: new Map() });
		useStore.setState({
			projects: [project],
			agents: [agentA, agentB],
		});
	});

	afterEach(() => {
		cleanup();
		useWorkSideStore.setState({ byRow: new Map() });
	});

	it("opens at Work in read-only mode with one close button and hides the header trigger", () => {
		renderConversation(directRow(agentA));

		const showWork = screen.getByRole("button", { name: t("work.conversation.showWork") });
		fireEvent.click(showWork);

		expect(screen.queryByRole("button", { name: t("work.conversation.showWork") })).toBeNull();
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const tabs = within(aside).getAllByRole("tab");
		expect(tabs.map((tab) => tab.textContent)).toEqual([
			t("work.side.tab.work"),
			t("work.side.tab.about"),
		]);
		expect(tabs[0].getAttribute("aria-selected")).toBe("true");

		const session = within(aside).getByTestId("work-session");
		expect(session.getAttribute("data-readonly")).toBe("true");
		expect(session.textContent).toBe("session:agent-a");
		// No second card header or message composer inside the right side.
		expect(within(aside).queryByRole("textbox")).toBeNull();
		expect(aside.querySelector('[data-slot="work-agent-card"]')).toBeNull();

		// One close button closes the side and restores "Show its work" in the head.
		fireEvent.click(within(aside).getByRole("button", { name: t("common.close") }));
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		expect(screen.getByRole("button", { name: t("work.conversation.showWork") })).toBeTruthy();
	});

	it("keeps the panel and its tab with each agent across switches, including an Escape close", () => {
		const { rerender } = renderConversation(directRow(agentA));
		const show = (agent: Agent) => rerender(
			<TooltipProvider>
				<WorkDirectConversation row={directRow(agent)} />
			</TooltipProvider>,
		);
		fireEvent.click(screen.getByRole("button", { name: t("work.conversation.showWork") }));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		const workTab = within(aside).getByRole("tab", { name: t("work.side.tab.work") });
		const aboutTab = within(aside).getByRole("tab", { name: t("work.side.tab.about") });

		fireEvent.keyDown(workTab, { key: "ArrowRight" });
		expect(aboutTab.getAttribute("aria-selected")).toBe("true");
		expect(document.activeElement).toBe(aboutTab);
		expect(within(aside).getByTestId("account-switcher").textContent).toBe("account:agent-a");

		show(agentB);
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("work.conversation.showWork") }));
		expect(screen.getByTestId("work-session").textContent).toBe("session:agent-b");
		show(agentA);
		expect(screen.getByTestId("account-switcher").textContent).toBe("account:agent-a");
		show(agentB);
		expect(screen.getByTestId("work-session").textContent).toBe("session:agent-b");
		const asideB = screen.getByRole("complementary", { name: t("work.side.label") });
		fireEvent.click(within(asideB).getByRole("tab", { name: t("work.side.tab.about") }));
		expect(
			within(asideB).getByRole("tab", { name: t("work.side.tab.about") }).getAttribute("aria-selected"),
		).toBe("true");
		expect(within(asideB).getByTestId("account-switcher").textContent).toBe("account:agent-b");
		expect(within(asideB).getByText("agent/release-notes")).toBeTruthy();

		// Escape closes the right side and restores focus to "Show its work".
		fireEvent.keyDown(asideB, { key: "Escape" });
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		expect(document.activeElement).toBe(
			screen.getByRole("button", { name: t("work.conversation.showWork") }),
		);
		show(agentA);
		expect(screen.getByTestId("account-switcher").textContent).toBe("account:agent-a");
		show(agentB);
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
	});

	it("exposes Agent, Account, Runs on, Branch, Rename, Show in Space, and conditional Update in About", () => {
		mocks.olderAgents = [{ agentId: agentA.id }];
		useWorkSideStore.getState().openTab(directRow(agentA).key, "about");
		renderConversation(directRow(agentA));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(within(aside).getByText("Claude Code")).toBeTruthy();
		expect(within(aside).getByText(t("common.backend.thisComputer"))).toBeTruthy();
		expect(within(aside).getByText("agent/login-fix")).toBeTruthy();
		expect(within(aside).getByTestId("account-switcher")).toBeTruthy();

		fireEvent.click(within(aside).getByRole("button", { name: t("work.detail.showInSpace") }));
		expect(mocks.revealAgent).toHaveBeenCalledWith(agentA.id);

		fireEvent.click(within(aside).getByRole("button", { name: t("agents.update.open") }));
		expect(mocks.openAgentUpdate).toHaveBeenCalledTimes(1);

		fireEvent.click(within(aside).getByRole("button", { name: t("common.agentRename.tooltip") }));
		expect(screen.getByRole("dialog", { name: t("common.agentRename.title") })).toBeTruthy();
	});

	it("opens the About tab from the agent name menu in the conversation head", () => {
		renderConversation(directRow(agentA));

		fireEvent.keyDown(screen.getByRole("button", { name: agentA.name }), { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t("work.side.tab.about") }));
		expect(screen.queryByRole("menu")).toBeNull();
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(
			within(aside).getByRole("tab", { name: t("work.side.tab.about") }).getAttribute("aria-selected"),
		).toBe("true");
		expect(within(aside).getByTestId("account-switcher").getAttribute("data-variant")).toBe("value");
	});

	it("shows 'N working' in the head when managed agents work and opens Team on click", () => {
		const managedWorker: Agent = {
			...agentB,
			runParent: { agentId: agentA.id },
		};
		useStore.setState({
			projects: [project],
			agents: [agentA, managedWorker],
		});
		useAgentAttention.setState({
			displayStates: {
				[managedWorker.id]: "working",
			},
		});

		renderConversation(directRow(agentA));
		const workingButton = screen.getByRole("button", {
			name: t("agents.row.managedWorking", { n: 1 }),
		});
		fireEvent.click(workingButton);

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(
			within(aside).getByRole("tab", { name: t("work.side.tab.team") }).getAttribute("aria-selected"),
		).toBe("true");
	});

	it("hides Update in About when the agent is already current", () => {
		mocks.olderAgents = [];
		useWorkSideStore.getState().openTab(directRow(agentA).key, "about");
		renderConversation(directRow(agentA));

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(within(aside).queryByRole("button", { name: t("agents.update.open") })).toBeNull();
	});
});
