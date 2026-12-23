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
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import type { ForgeReviewAnswer } from "@/lib/ipc/diffReview";
import type { WorkClaimListResultV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { workTeamGithubCache } from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	readWorkClaims: vi.fn<() => Promise<WorkClaimListResultV1>>(),
	ghIssueSummaries: vi.fn<
		(
			repo: string,
			numbers: readonly number[],
		) => Promise<ReadonlyMap<number, GitHubIssueSummary> | null>
	>(),
	agentPullRequest: vi.fn<
		(repo: string, branch: string) => Promise<ForgeReviewAnswer>
	>(),
	openExternalUrl: vi.fn(),
}));

vi.mock("@/lib/ipc/dureWorkClaims", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/ipc/dureWorkClaims")>();
	return {
		...actual,
		readWorkClaims: () => mocks.readWorkClaims(),
	};
});

vi.mock("@/lib/ipc/github", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc/github")>();
	return {
		...actual,
		ghIssueSummaries: (repo: string, numbers: readonly number[]) =>
			mocks.ghIssueSummaries(repo, numbers),
	};
});

vi.mock("@/lib/ipc/diffReview", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc/diffReview")>();
	return {
		...actual,
		agentPullRequest: (repo: string, branch: string) =>
			mocks.agentPullRequest(repo, branch),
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
		mocks.ghIssueSummaries.mockReset();
		mocks.agentPullRequest.mockReset();
		mocks.openExternalUrl.mockReset();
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
		useWorkConversationStore.setState({ selected: null, all: false });
	});

	it("shows the Team tab with the managed agent count only for agents that manage others", () => {
		mocks.readWorkClaims.mockResolvedValue({ claims: [], complete: true });

		const { rerender } = render(
			<TooltipProvider>
				<WorkSide
					agent={lead}
					tab="team"
					onSelectTab={() => {}}
					onClose={() => {}}
				/>
			</TooltipProvider>,
		);
		expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
			t("work.side.tab.work"),
			`${t("work.side.tab.team")}3`,
			t("work.side.tab.files"),
			t("work.side.tab.about"),
		]);
		const teamTab = screen.getByRole("tab", {
			name: t("work.side.tab.team"),
		});
		expect(
			teamTab.querySelector('[data-slot="work-side-team-count"]')?.textContent,
		).toBe("3");

		rerender(
			<TooltipProvider>
				<WorkSide
					agent={workerA}
					tab="team"
					onSelectTab={() => {}}
					onClose={() => {}}
				/>
			</TooltipProvider>,
		);
		expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
			t("work.side.tab.work"),
			t("work.side.tab.files"),
			t("work.side.tab.about"),
		]);
	});

	it("renders Waits for you, In progress, folded Finished with chevron, issue #N, and PR #N labels via agentPullRequest", async () => {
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
						branch: "agent/faster-start",
						note: "Fallback claim note",
						paths: [],
					},
				},
			],
		});
		mocks.ghIssueSummaries.mockResolvedValue(
			new Map([
				[
					412,
					{
						number: 412,
						title: "Say what went wrong when sign-in fails",
						closed: false,
						url: "https://github.com/hebbianai/dure/issues/412",
					},
				],
			]),
		);
		mocks.agentPullRequest.mockImplementation(async (_repo, branch) => {
			if (branch === "agent/login-fix") {
				return {
					kind: "open",
					review: {
						number: 418,
						title: "fix: sign-in",
						state: "OPEN",
						url: "https://github.com/hebbianai/dure/pull/418",
						isDraft: false,
						baseRef: "main",
						requestedReviewers: [],
						reviewDecision: "",
					},
				};
			}
			if (branch === "agent/faster-start") {
				return {
					kind: "open",
					review: {
						number: 421,
						title: "perf: faster start",
						state: "MERGED",
						url: "https://github.com/hebbianai/dure/pull/421",
						isDraft: false,
						baseRef: "main",
						requestedReviewers: [],
						reviewDecision: "",
					},
				};
			}
			return { kind: "none" };
		});

		render(
			<TooltipProvider>
				<WorkSide
					agent={lead}
					tab="team"
					onSelectTab={() => {}}
					onClose={() => {}}
				/>
			</TooltipProvider>,
		);

		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		expect(
			await within(aside).findByText("Say what went wrong when sign-in fails"),
		).toBeTruthy();
		expect(
			within(aside).getByText("Can I run the migration on the test database?"),
		).toBeTruthy();
		expect(within(aside).getByText("#999")).toBeTruthy();
		expect(within(aside).getByText("Fallback claim note")).toBeTruthy();

		// Issue chip reads #412 and opens the issue URL.
		const issueChip = await within(aside).findByRole("button", {
			name: "#412",
		});
		fireEvent.click(issueChip);
		expect(mocks.openExternalUrl).toHaveBeenCalledWith(
			"https://github.com/hebbianai/dure/issues/412",
		);

		// Open PR reads "PR #418"; merged PR reads "PR #421 merged".
		const prChip = await within(aside).findByRole("button", {
			name: t("work.side.team.pr", { number: 418 }),
		});
		fireEvent.click(prChip);
		expect(mocks.openExternalUrl).toHaveBeenCalledWith(
			"https://github.com/hebbianai/dure/pull/418",
		);
		expect(
			await within(aside).findByRole("button", {
				name: t("work.side.team.prMerged", { number: 421 }),
			}),
		).toBeTruthy();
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

		// Finished section starts folded with a disclosure chevron and reveals ended agent on click.
		expect(within(aside).queryByText("old-cleanup")).toBeNull();
		const finishedToggle = within(aside).getByRole("button", {
			name: t("work.side.team.finished", { count: 1 }),
		});
		expect(finishedToggle.querySelector("svg")).not.toBeNull();
		fireEvent.click(finishedToggle);
		await waitFor(() => {
			expect(within(aside).getByText("old-cleanup")).toBeTruthy();
		});
	});
});
