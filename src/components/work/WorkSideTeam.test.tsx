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
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkSide } from "@/components/work/WorkSide";
import { t } from "@/lib/i18n";
import type { WorkClaimListResultV1 } from "@/lib/ipc/dureWorkClaims";
import type {
	GitHubBranchPullRequest,
	GitHubIssueSummary,
} from "@/lib/ipc/github";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { workTeamGithubCache } from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	readWorkClaims: vi.fn<() => Promise<WorkClaimListResultV1>>(),
	ghIssueSummary: vi.fn<(repo: string, num: number) => Promise<GitHubIssueSummary | null>>(),
	ghPullRequestForBranch: vi.fn<(repo: string, branch: string) => Promise<GitHubBranchPullRequest | null>>(),
	openExternalUrl: vi.fn(),
}));

vi.mock("@/lib/ipc/dureWorkClaims", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc/dureWorkClaims")>();
	return {
		...actual,
		readWorkClaims: () => mocks.readWorkClaims(),
	};
});

vi.mock("@/lib/ipc/github", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc/github")>();
	return {
		...actual,
		ghIssueSummary: (repo: string, num: number) => mocks.ghIssueSummary(repo, num),
		ghPullRequestForBranch: (repo: string, branch: string) =>
			mocks.ghPullRequestForBranch(repo, branch),
	};
});

vi.mock("@/lib/platform/externalOpen", () => ({
	openExternalUrl: (url: string) => mocks.openExternalUrl(url),
}));

vi.mock("@/components/work/WorkConversation", () => ({
	WorkConversation: () => <div data-testid="work-session" />,
}));

const project: Project = {
	id: "proj-dure",
	name: "dure",
	kind: "local",
	path: "/work/dure",
	isRepo: true,
};

const lead: Agent = {
	id: "lead-1",
	name: "dure-lead",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "sess-lead",
	sessionKind: "pty",
	worktreePath: "/work/dure",
	branch: "main",
};

const workerA: Agent = {
	id: "w-login",
	name: "login-fix",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "sess-login",
	sessionKind: "pty",
	worktreePath: "/work/dure/.worktrees/login-fix",
	branch: "agent/login-fix",
	runParent: { agentId: lead.id },
};

const workerB: Agent = {
	id: "w-bench",
	name: "bench-runner",
	nameSupplied: true,
	provider: "codex",
	projectId: project.id,
	sessionId: "sess-bench",
	sessionKind: "pty",
	worktreePath: "/work/dure/.worktrees/bench-runner",
	branch: "agent/faster-start",
	runParent: { agentId: lead.id },
};

const workerDone: Agent = {
	id: "w-done",
	name: "old-cleanup",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "sess-done",
	sessionKind: "pty",
	worktreePath: "/work/dure/.worktrees/old-cleanup",
	branch: "",
	runParent: { agentId: lead.id },
};

describe("WorkSideTeam", () => {
	beforeEach(() => {
		workTeamGithubCache.clear();
		mocks.readWorkClaims.mockReset();
		mocks.ghIssueSummary.mockReset();
		mocks.ghPullRequestForBranch.mockReset();
		mocks.openExternalUrl.mockReset();
		useWorkSideStore.setState({ open: true, tab: "team" });
		useWorkConversationStore.setState({ selected: null, all: false });
		useAgentAttention.setState({
			displayStates: {
				[workerA.id]: "input",
				[workerB.id]: "working",
				[workerDone.id]: "exited",
			},
		});
		useStore.setState({
			projects: [project],
			agents: [lead, workerA, workerB, workerDone],
			sessionAgentRuntimeState: {
				[workerA.sessionId]: {
					schemaVersion: 1,
					sessionId: workerA.sessionId,
					lifecycle: "running",
					activity: "waiting",
					attention: "input_required",
					attentionId: "att-1",
					questionRequest: {
						questions: [
							{
								question: "Can I run the migration on the test database?",
								options: [],
							},
						],
					},
				} as never,
			},
		});
	});

	afterEach(() => {
		cleanup();
		workTeamGithubCache.clear();
		useWorkSideStore.setState({ open: false, tab: "work" });
		useWorkConversationStore.setState({ selected: null, all: false });
	});

	it("shows the Team tab only for agents that manage others", () => {
		mocks.readWorkClaims.mockResolvedValue({ claims: [], complete: true });

		const { rerender } = render(
			<TooltipProvider>
				<WorkSide agent={lead} onClose={() => {}} />
			</TooltipProvider>,
		);
		expect(
			screen.getAllByRole("tab").map((tab) => tab.textContent),
		).toEqual([
			t("work.side.tab.work"),
			t("work.side.tab.team"),
			t("work.side.tab.about"),
		]);

		rerender(
			<TooltipProvider>
				<WorkSide agent={workerA} onClose={() => {}} />
			</TooltipProvider>,
		);
		expect(
			screen.getAllByRole("tab").map((tab) => tab.textContent),
		).toEqual([t("work.side.tab.work"), t("work.side.tab.about")]);
	});

	it("renders Waits for you, In progress, and folded Finished jobs with PR chips and fallback notes", async () => {
		const now = Date.now();
		mocks.readWorkClaims.mockResolvedValue({
			complete: true,
			claims: [
				{
					schemaVersion: 1,
					claimedAtMs: now - 120_000,
					updatedAtMs: now - 60_000,
					claim: {
						repository: "/work/dure/.git",
						holder: "h-login",
						sessionId: workerA.sessionId,
						issue: "412",
						branch: "agent/login-fix",
						paths: [],
					},
				},
				{
					schemaVersion: 1,
					claimedAtMs: now - 90_000,
					updatedAtMs: now - 30_000,
					claim: {
						repository: "/work/dure/.git",
						holder: "h-bench",
						worktree: workerB.worktreePath,
						issue: "999",
						note: "Fallback claim note",
						paths: [],
					},
				},
			],
		});
		mocks.ghIssueSummary.mockImplementation(async (_repo, num) =>
			num === 412
				? { number: 412, title: "Say what went wrong when sign-in fails", closed: false }
				: null,
		);
		mocks.ghPullRequestForBranch.mockImplementation(async (_repo, branch) =>
			branch === "agent/login-fix"
				? {
						number: 412,
						title: "fix: sign-in",
						state: "open",
						headRefName: "agent/login-fix",
						url: "https://github.com/hebbianai/dure/pull/412",
					}
				: null,
		);

		render(
			<TooltipProvider>
				<WorkSide agent={lead} onClose={() => {}} />
			</TooltipProvider>,
		);

		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(
			await within(aside).findByText("Say what went wrong when sign-in fails"),
		).toBeTruthy();
		expect(
			within(aside).getByText("Can I run the migration on the test database?"),
		).toBeTruthy();
		expect(within(aside).getByText("#999")).toBeTruthy();
		expect(within(aside).getByText("Fallback claim note")).toBeTruthy();

		// PR chip opens external URL without selecting the row.
		const prChip = await within(aside).findByRole("button", { name: "#412" });
		fireEvent.click(prChip);
		expect(mocks.openExternalUrl).toHaveBeenCalledWith(
			"https://github.com/hebbianai/dure/pull/412",
		);
		expect(useWorkConversationStore.getState().selected).toBeNull();

		// Clicking the job row selects the worker's conversation.
		fireEvent.click(
			within(aside).getByRole("button", {
				name: "Say what went wrong when sign-in fails",
			}),
		);
		expect(useWorkConversationStore.getState().selected).toBe(
			`local\n${workerA.id}`,
		);

		// Finished section starts folded and reveals ended agent on click.
		expect(within(aside).queryByText("old-cleanup")).toBeNull();
		const finishedToggle = within(aside).getByRole("button", {
			name: t("work.side.team.finished", { count: 1 }),
		});
		fireEvent.click(finishedToggle);
		await waitFor(() => {
			expect(within(aside).getByText("old-cleanup")).toBeTruthy();
		});
	});
});
