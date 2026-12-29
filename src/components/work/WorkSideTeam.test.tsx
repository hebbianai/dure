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
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkSide } from "@/components/work/WorkSide";
import { WorkSideTeam } from "@/components/work/WorkSideTeam";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { currentLang, listOf, setLang, t } from "@/lib/i18n";
import type { ForgeReviewAnswer } from "@/lib/ipc/diffReview";
import type { WorkClaimListResultV1 } from "@/lib/ipc/dureWorkClaims";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { TEAM_GITHUB_REFRESH_MS, workTeamGithubCache } from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import { waitingReview } from "@/test/waitingReviewFixture";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	readRun: vi.fn(),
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
	chooseAgentManager: vi.fn<
		(
			profileId: string,
			agentIds: readonly string[],
			managerChoice: AgentManagerChoiceV1,
			managerHere?: boolean,
		) => Promise<void>
	>(),
}));

vi.mock("@/lib/ipc/dureAgentManager", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/ipc/dureAgentManager")>();
	return {
		...actual,
		chooseAgentManager: (
			profileId: string,
			agentIds: readonly string[],
			managerChoice: AgentManagerChoiceV1,
			managerHere?: boolean,
		) =>
			mocks.chooseAgentManager(profileId, agentIds, managerChoice, managerHere),
	};
});

vi.mock("@/lib/ipc/dureAgentRun", async (original) => ({
	...(await original<object>()),
	createRunRequester: (_invoke: unknown, profile: string) =>
		(...args: unknown[]) => mocks.readRun(profile, ...args),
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

// The person's conversations with their agents, as the direct list holds them.
const direct = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("@/lib/team/direct/appDirectConversations", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/team/direct/appDirectConversations")>()),
	useDirectConversations: () => ({ rows: direct.rows, unread: 0, asking: 0, sources: [], more: false }),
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
		direct.rows = [];
		workTeamGithubCache.clear();
		mocks.readWorkClaims.mockReset();
		mocks.readRun.mockReset().mockResolvedValue({ result: { runs: [] } });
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

	it("says of a worker that nobody knows whether it has the person's message, as its row in the list does (#4301)", async () => {
		mocks.readWorkClaims.mockResolvedValue({ claims: [], complete: true });
		mocks.ghIssueSummaries.mockResolvedValue(new Map());
		mocks.agentPullRequest.mockResolvedValue({ kind: "none" });
		direct.rows = [
			{
				key: `${LOCAL_BACKEND_PROFILE}\n${workerB.id}`,
				source: { profile: LOCAL_BACKEND_PROFILE },
				conversation: "cnv-bench",
				kind: "dm",
				with: [{ principal: "prn-bench", kind: "agent", agentId: workerB.id, name: workerB.name }],
				newest: { seq: 2, atMs: Date.now() - 60_000, author: "prn-reader", text: "Run the benchmark again.", files: 0 },
				// Words of the agent's wait unread too: the row still says why it waits.
				unread: 1,
				asking: 0,
				lastReadSeq: 1,
				messagesUnconfirmed: true,
			},
		];
		render(
			<TooltipProvider>
				<WorkSideTeam agent={lead} />
			</TooltipProvider>,
		);
		await act(async () => {});
		const words = await screen.findByText(t("work.conversations.deliveryUnconfirmed"));
		const row = words.closest("li");
		expect(row?.textContent).toContain(workerB.name);
		// The person's own message is not a request's words.
		expect(screen.queryByText("Run the benchmark again.")).toBeNull();
		// It stands with what waits for the person, not with what is in progress.
		const waits = screen.getByText(t("work.side.team.waitsForYou")).closest("section");
		expect(waits?.contains(row ?? null)).toBe(true);
	});

	it("leaves a stopped worker with such a message out of what waits for the person (#4301)", async () => {
		mocks.readWorkClaims.mockResolvedValue({ claims: [], complete: true });
		mocks.ghIssueSummaries.mockResolvedValue(new Map());
		mocks.agentPullRequest.mockResolvedValue({ kind: "none" });
		act(() => useAgentAttention.setState({ displayStates: { [workerA.id]: "input", [workerB.id]: "exited", [workerDone.id]: "exited" } }));
		direct.rows = [
			{
				key: `${LOCAL_BACKEND_PROFILE}\n${workerB.id}`,
				source: { profile: LOCAL_BACKEND_PROFILE },
				conversation: "cnv-bench",
				kind: "dm",
				with: [{ principal: "prn-bench", kind: "agent", agentId: workerB.id, name: workerB.name }],
				newest: { seq: 2, atMs: Date.now() - 60_000, author: "prn-reader", text: "Run the benchmark again.", files: 0 },
				unread: 0,
				asking: 0,
				lastReadSeq: 2,
				messagesUnconfirmed: true,
			},
		];
		render(
			<TooltipProvider>
				<WorkSideTeam agent={lead} />
			</TooltipProvider>,
		);
		await act(async () => {});
		// It takes nothing until someone resumes it: the worker that asks still waits, it doesn't.
		const waits = screen.getByText(t("work.side.team.waitsForYou")).closest("section");
		expect(waits?.textContent).toContain(workerA.name);
		expect(waits?.textContent).not.toContain(workerB.name);
		// Its job is among the finished ones, and says so there.
		expect(screen.queryByText(t("work.conversations.deliveryUnconfirmed"))).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("work.side.team.finished", { count: 2 }) }));
		const words = await screen.findByText(t("work.conversations.deliveryUnconfirmed"));
		expect(words.closest("li")?.textContent).toContain(workerB.name);
	});

	it("reads the claims again once this computer's backend is up (#4418)", async () => {
		const tell = (start: "starting" | "up" | null) =>
			act(async () => usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } }));
		await tell("starting");
		mocks.readWorkClaims.mockRejectedValueOnce(new Error("not started yet"));
		mocks.readWorkClaims.mockResolvedValue({
			complete: true,
			claims: [
				{
					schemaVersion: 1,
					claimedAtMs: 1,
					updatedAtMs: 2,
					claim: { repository: "/work/dure/.git", holder: "h", sessionId: workerA.sessionId, issue: "412", paths: [] },
				},
			],
		});
		mocks.ghIssueSummaries.mockResolvedValue(new Map());
		mocks.agentPullRequest.mockResolvedValue({ kind: "none" });
		render(
			<TooltipProvider>
				<WorkSideTeam agent={lead} />
			</TooltipProvider>,
		);
		await act(async () => {});
		expect(screen.queryByText(/412/)).toBeNull();
		await tell("up");
		await waitFor(() => expect(screen.getAllByText(/412/).length).toBeGreaterThan(0));
		expect(mocks.readWorkClaims).toHaveBeenCalledTimes(2);
		await tell(null);
	});

	it.each([
		["opened", "failed", "OPEN", "PR #12 checks failed"],
		["reopened", "failed", "OPEN", "PR #12 checks failed"],
		["opened", "passed", "OPEN", "PR #12"],
		["opened", "running", "OPEN", "PR #12"],
		["opened", undefined, "OPEN", "PR #12"],
		["merged", "failed", "MERGED", "PR #12 merged"],
		["closed", "failed", "CLOSED", "PR #12 closed"],
		["opened", "failed", "MERGED", "PR #12 merged"],
	] as const)("shows %s checks %s on a %s chip as %s", async (state, check, chipState, label) => {
		const language = currentLang();
		setLang("en");
		onTestFinished(() => setLang(language));
		const url = "https://github.com/orbit/atlas/pull/12";
		mocks.readWorkClaims.mockResolvedValue({
			complete: true,
			claims: [{
				schemaVersion: 1, claimedAtMs: 1, updatedAtMs: 2,
				claim: { holder: "orbit", repository: "/repo", sessionId: workerA.sessionId, branch: workerA.branch, paths: [] },
			}],
		});
		mocks.agentPullRequest.mockResolvedValue({
			kind: "open",
			review: { number: 12, title: "Orbit", state: chipState, url, isDraft: false, baseRef: "main", requestedReviewers: [], reviewDecision: "" },
		});
		const checks = check && { state: check, headCommit: "a".repeat(40), atMs: 123 };
		mocks.readRun.mockResolvedValue({ result: { runs: [{
			agentId: workerA.id, operationId: "orbit-run", pullRequests: [{ number: 12, url, state, checks }],
		}] } });

		await act(async () => { render(<WorkSideTeam agent={lead} />); });
		const chip = screen.getByRole("button", { name: label });
		expect(chip.classList.contains("text-status-warn")).toBe(label.endsWith("failed"));
		fireEvent.click(chip);
		expect(mocks.openExternalUrl).toHaveBeenCalledWith(url);
		expect(mocks.agentPullRequest).toHaveBeenCalledTimes(1);
		expect(mocks.readRun.mock.calls).toEqual(chipState === "OPEN" ? [[
			"local", "agent_spawn.list", { schemaVersion: 1, selector: workerA.id }, { kind: "complete_selected_snapshot" },
		]] : []);
	});

	describe("stored checks on open Team pull requests", () => {
		const url = "https://github.com/orbit/atlas/pull/12";
		const repository = "/work/dure/.git";
		const warning = "PR #12 checks failed";
		const review = {
			number: 12, title: "Orbit", state: "OPEN", url, isDraft: false,
			baseRef: "main", requestedReviewers: [], reviewDecision: "",
		};
		function claim(worker: Agent, holder = worker.id) {
			return {
				schemaVersion: 1 as const, claimedAtMs: 1, updatedAtMs: 2,
				claim: { repository, holder, sessionId: worker.sessionId, branch: workerA.branch, paths: [] },
			};
		}
		function listed(worker: Agent, state = "failed", unobserved?: string) {
			const checks = { state, headCommit: "a".repeat(40), atMs: 123 };
			return { result: {
				runs: [{ agentId: worker.id, operationId: "orbit-run", pullRequests: [{ number: 12, url, state: "opened", checks }] }],
				pullRequestObservation: unobserved && [{ repository: unobserved, reason: "timed_out", sinceMs: 100, retryAtMs: 500 }],
			} };
		}
		const show = () => act(async () => { render(<WorkSideTeam agent={lead} />); });
		beforeEach(() => {
			const language = currentLang();
			setLang("en");
			onTestFinished(() => setLang(language));
			mocks.readWorkClaims.mockResolvedValue({ complete: true, claims: [claim(workerA)] });
			mocks.agentPullRequest.mockResolvedValue({ kind: "open", review });
			mocks.readRun.mockResolvedValue(listed(workerA));
		});

		it.each([
			{ total: 2, passed: 2, failed: 0, pending: 0 },
			{ total: 2, passed: 1, failed: 0, pending: 1 },
			{ total: 0, passed: 0, failed: 0, pending: 0 },
		])("honors the current forge summary over a stored failure ($passed passed, $pending pending)", async (checks) => {
			mocks.agentPullRequest.mockResolvedValue({ kind: "open", review: { ...review, checks } });
			await show();
			expect(workTeamGithubCache.peekPullRequest(workerA.worktreePath, workerA.branch)).toMatchObject({ checks });
			expect(screen.getByRole("button", { name: "PR #12" })).toBeTruthy();
			expect(mocks.agentPullRequest).toHaveBeenCalledOnce();
		});

		it.each([
			["waiting", "Waits for Finch on 7ac412e"],
			["yes", "Yes from Finch on 7ac412e"],
			["not-yet", "Not yet from Finch: the migration drops old payments."],
		] as const)("shows a %s review even after checks pass", async (state, words) => {
			const head = "7ac412e".padEnd(40, "a");
			const reason = state === "not-yet" ? "the migration drops old payments." : "";
			const result = listed(workerA, "passed");
			Object.assign(result.result.runs[0].pullRequests[0], { review: { state, reader: "Finch", head, reason } });
			mocks.readRun.mockResolvedValue(result);
			mocks.agentPullRequest.mockResolvedValue({ kind: "open", review: {
				...review, checks: { total: 1, passed: 1, failed: 0, pending: 0 },
			} });
			await show();
			const line = screen.getByText(words);
			expect(line.classList.contains("text-status-warn")).toBe(state === "not-yet");
			expect(mocks.readRun).toHaveBeenCalledOnce();
			expect(mocks.agentPullRequest).toHaveBeenCalledOnce();
		});

		it("groups a worker waiting for a reader under Waits for you until the question goes", async () => {
			useAgentAttention.setState({ displayStates: { [workerA.id]: "working" } });
			await show();
			expect(screen.queryByText("Waits for you")).toBeNull();
			act(() => useAgentAttention.setState({ waitingReviews: [{ ...waitingReview, authorId: workerA.id }] }));
			const section = screen.getByText("Waits for you").closest("section")!;
			expect(within(section).getByText("PR #12 checks failed")).toBeTruthy();
			act(() => useAgentAttention.setState({ waitingReviews: [] }));
			expect(screen.queryByText("Waits for you")).toBeNull();
		});

		it.each([
			["en", "yes", "Yes from you on 6ae32d9"],
			["ko", "yes", "내가 6ae32d9를 승인했습니다"],
			["en", "not-yet", "Not yet from you: "],
			["ko", "not-yet", "내가 아직 승인하지 않았습니다: "],
		] as const)("attributes a person's %s %s to the person", async (lang, state, words) => {
			setLang(lang);
			const reason = state === "not-yet" ? "  Keep {reader}\n$&  " : "";
			const result = listed(workerA, "passed");
			Object.assign(result.result.runs[0].pullRequests[0], {
				review: { state, reader: "Finch", answeredBy: "person", head: "6ae32d9".padEnd(40, "0"), reason },
			});
			mocks.readRun.mockResolvedValue(result);
			await show();
			expect(screen.getByText((_, node) => node?.tagName === "P" && node.textContent === words + reason)).toBeTruthy();
		});

		it("wraps the entire reader name and verbatim reason in Korean", async () => {
			setLang("ko");
			const reader = "Finch".repeat(35);
			const reason = `  ${"migration".repeat(250)}\n{reader} $&  `;
			const result = listed(workerA);
			Object.assign(result.result.runs[0].pullRequests[0], {
				review: { state: "not-yet", reader, reason, head: "b".repeat(64) },
			});
			mocks.readRun.mockResolvedValue(result);
			await show();
			const line = screen.getByText((_, node) => node?.textContent === `${reader}가 아직 승인하지 않았습니다: ${reason}` && node.classList.contains("text-status-warn"));
			expect(line.className).toContain("overflow-wrap:anywhere");
			expect(line.className).not.toMatch(/truncate|clamp/);
		});

		it("drops a stored failure when this repository stops being observed", async () => {
			vi.useFakeTimers();
			onTestFinished(() => { vi.useRealTimers(); });
			mocks.readRun.mockResolvedValueOnce(listed(workerA, "failed", "/other/.git"))
				.mockResolvedValue(listed(workerA, "failed", repository));
			await show();
			expect(screen.getByRole("button", { name: warning })).toBeTruthy();
			await act(() => vi.advanceTimersByTimeAsync(TEAM_GITHUB_REFRESH_MS));
			expect(screen.getByRole("button", { name: "PR #12" })).toBeTruthy();
		});

		it.each(["passed", "unavailable", "forge passed"])("clears the warning at refresh when checks are %s", async (next) => {
			vi.useFakeTimers();
			onTestFinished(() => { vi.useRealTimers(); });
			await show();
			expect(screen.getByRole("button", { name: warning })).toBeTruthy();
			if (next === "forge passed") {
				mocks.agentPullRequest.mockResolvedValue({ kind: "open", review: {
					...review, checks: { total: 1, passed: 1, failed: 0, pending: 0 },
				} });
			} else if (next === "passed") mocks.readRun.mockResolvedValue(listed(workerA, next));
			else mocks.readRun.mockRejectedValue(new Error("offline"));
			await act(() => vi.advanceTimersByTimeAsync(TEAM_GITHUB_REFRESH_MS));
			expect(screen.getByRole("button", { name: "PR #12" })).toBeTruthy();
			expect(mocks.agentPullRequest).toHaveBeenCalledTimes(2);
		});

		it.each([1, 2])("marks the same PR in %i job(s) with the opening agent listed second", async (jobs) => {
			const second = { ...workerB, branch: workerA.branch, worktreePath: workerA.worktreePath };
			useStore.setState({ agents: [lead, workerA] });
			mocks.readWorkClaims.mockResolvedValue({
				complete: true, claims: [claim(workerA), claim(second, jobs === 1 ? workerA.id : second.id)],
			});
			mocks.readRun.mockImplementation(async (_profile, _op, body) =>
				body.selector === second.id ? listed(second) : { result: { runs: [] } });
			await show();
			expect(screen.getByRole("button", { name: "PR #12" })).toBeTruthy();
			await act(async () => { useStore.setState({ agents: [lead, workerA, second] }); });
			expect(screen.getAllByRole("button", { name: warning })).toHaveLength(jobs);
			await act(async () => { useStore.setState({ agents: [lead, second] }); });
			expect(screen.getByRole("button", { name: warning })).toBeTruthy();
			expect(mocks.readRun.mock.calls.map((call) => call[2].selector)).toEqual([workerA.id, second.id]);
			expect(mocks.agentPullRequest).toHaveBeenCalledOnce();
		});

		it("uses a passing summary for the same URL across two checkouts", async () => {
			mocks.readWorkClaims.mockResolvedValue({ complete: true, claims: [claim(workerA), claim(workerB)] });
			mocks.agentPullRequest.mockImplementation(async (repo) => ({
				kind: "open",
				review: repo === workerB.worktreePath
					? { ...review, checks: { total: 1, passed: 1, failed: 0, pending: 0 } }
					: review,
			}));
			await show();
			expect(screen.getAllByRole("button", { name: "PR #12" })).toHaveLength(2);
		});

		it("does not read any Run until the cache has an open pull request", async () => {
			mocks.agentPullRequest.mockResolvedValue({ kind: "none" });
			await show();
			expect(mocks.agentPullRequest).toHaveBeenCalledOnce();
			expect(mocks.readRun).not.toHaveBeenCalled();
		});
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

describe("WorkSideTeam across computers", () => {
	const REPOSITORY = "github.com/hebbianai/dure";
	const SERVER = "build-box";
	const PROFILE = "build-backend";
	const here: Project = { ...project, repositoryKey: REPOSITORY };
	const there: Project = {
		id: "proj-dure-server",
		name: "dure",
		kind: "ssh",
		sshHostId: "host-build",
		path: "/srv/dure",
		isRepo: true,
		repositoryKey: REPOSITORY,
	};
	const runsHere = {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		backendProfileId: "local",
		workspaceId: "workspace-dure",
	} as const;
	const localLead: Agent = {
		...lead,
		runtimeBinding: { ...runsHere, sessionId: lead.sessionId },
	};
	const localWorker: Agent = {
		...workerA,
		runtimeBinding: { ...runsHere, sessionId: workerA.sessionId },
	};
	const onServer = (id: string, name: string, extra: Partial<Agent> = {}): Agent => ({
		id,
		name,
		nameSupplied: true,
		provider: "codex",
		projectId: there.id,
		sessionId: `sess-${id}`,
		sessionKind: "ssh",
		worktreePath: `/srv/dure/.worktrees/${name}`,
		branch: "",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: PROFILE,
			backendProfileId: PROFILE,
			sessionId: `sess-${id}`,
			workspaceId: "workspace-dure-server",
			createIdempotencyKey: `create-${id}`,
			commandBridgeNonce: `nonce-${id}`,
		},
		...extra,
	});
	const renderTeam = (agent: Agent) =>
		render(
			<TooltipProvider>
				<WorkSide
					agent={agent}
					tab="team"
					onSelectTab={() => {}}
					onClose={() => {}}
				/>
			</TooltipProvider>,
		);
	const teamPanel = () =>
		document.querySelector<HTMLElement>('[data-slot="work-side-team"]');
	const tabs = () => screen.getAllByRole("tab").map((tab) => tab.textContent);
	const rowOf = (title: string) =>
		screen.getByRole("button", { name: title }).closest("li");

	beforeEach(() => {
		direct.rows = [];
		workTeamGithubCache.clear();
		mocks.readWorkClaims.mockReset();
		mocks.readWorkClaims.mockResolvedValue({ claims: [], complete: true });
		mocks.chooseAgentManager.mockReset();
		mocks.chooseAgentManager.mockResolvedValue(undefined);
		useAgentAttention.setState({ displayStates: {} });
		useStore.setState({
			projects: [here, there],
			sshHosts: [
				{
					id: "host-build",
					name: SERVER,
					host: "build.example.com",
					port: 22,
					user: "dev",
					auth: "auto",
				},
			],
			agents: [localLead],
			sessionAgentRuntimeState: {},
		});
	});

	afterEach(() => {
		cleanup();
		workTeamGithubCache.clear();
		useBackendCompatibilityStore.setState({ backends: [] });
		useStore.setState({ sshHosts: [] });
	});

	it("says which server a managed agent runs on, and nothing for one on this computer", async () => {
		useStore.setState({
			agents: [
				localLead,
				localWorker,
				onServer("s-bench", "bench-runner", {
					managerChoice: { agentId: lead.id },
				}),
			],
		});
		renderTeam(localLead);

		const place = t("agents.row.runsOn", { location: SERVER });
		await waitFor(() => {
			expect(rowOf("bench-runner")?.textContent).toContain(place);
		});
		expect(rowOf("login-fix")?.textContent).not.toContain(SERVER);

		// The words follow the backend's reach, as they do on an agent's row.
		act(() =>
			useBackendCompatibilityStore.setState({
				backends: [{ profileId: PROFILE, kind: "unreachable" } as never],
			}),
		);
		expect(rowOf("bench-runner")?.textContent).toContain(
			t("agents.row.runsOnUnreachable", { location: SERVER }),
		);
	});

	it("says the server for the agents of a lead that runs there too", async () => {
		const serverLead = onServer("s-lead", "server-lead");
		useStore.setState({
			agents: [
				serverLead,
				onServer("s-bench", "bench-runner", {
					runParent: { agentId: serverLead.id },
				}),
			],
		});
		render(<WorkSideTeam agent={serverLead} />);

		await waitFor(() => {
			expect(rowOf("bench-runner")?.textContent).toContain(
				t("agents.row.runsOn", { location: SERVER }),
			);
		});
	});

	it("names who is on the server when a job also has an agent on this computer", async () => {
		const onBench = onServer("s-bench", "bench-runner", {
			managerChoice: { agentId: lead.id },
		});
		const claimOf = (holder: string, sessionId: string) => ({
			schemaVersion: 1 as const,
			claimedAtMs: 1,
			updatedAtMs: 1,
			claim: {
				repository: "/work/dure/.git",
				holder,
				sessionId,
				issue: "418",
				branch: "",
				paths: [],
			},
		});
		mocks.readWorkClaims.mockResolvedValue({
			complete: true,
			claims: [
				claimOf("h-login", workerA.sessionId),
				claimOf("h-bench", onBench.sessionId),
			],
		});
		mocks.ghIssueSummaries.mockResolvedValue(null);
		mocks.agentPullRequest.mockResolvedValue({ kind: "none" });
		useStore.setState({ agents: [localLead, localWorker, onBench] });
		renderTeam(localLead);

		const place = t("agents.row.runsOn", { location: SERVER });
		await waitFor(() => {
			expect(rowOf("#418")?.textContent).toContain(
				listOf(["login-fix", "bench-runner"]),
			);
		});
		expect(rowOf("#418")?.textContent).toContain(`bench-runner ${place}`);
	});

	it("shows the Team tab to an agent that manages nobody when a server's agents have no manager, says so, and puts them under it", async () => {
		useStore.setState({
			agents: [
				localLead,
				onServer("s-bench", "bench-runner"),
				onServer("s-train", "gpu-train"),
			],
		});
		renderTeam(localLead);

		expect(tabs()).toEqual([
			t("work.side.tab.work"),
			t("work.side.tab.team"),
			t("work.side.tab.files"),
			t("work.side.tab.about"),
		]);
		expect(teamPanel()?.querySelector("p")?.textContent).toBe(
			t("work.side.team.unmanagedMany", { n: 2, servers: SERVER }),
		);
		// What the move does not do is said under the button.
		expect(teamPanel()?.textContent).toContain(
			t("work.side.team.moveUnderNote"),
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.side.team.moveUnder") }),
		);
		expect(mocks.chooseAgentManager).toHaveBeenCalledWith(
			PROFILE,
			["s-bench", "s-train"],
			{ agentId: lead.id },
			true,
		);
		// The tab lists them at once, each on its server.
		const place = t("agents.row.runsOn", { location: SERVER });
		await waitFor(() => {
			expect(rowOf("bench-runner")?.textContent).toContain(place);
		});
		expect(rowOf("gpu-train")?.textContent).toContain(place);
		expect(tabs()).toContain(`${t("work.side.tab.team")}2`);
	});

	it("names the one agent a server runs without a manager", () => {
		useStore.setState({
			agents: [localLead, onServer("s-bench", "bench-runner")],
		});
		renderTeam(localLead);

		expect(teamPanel()?.querySelector("p")?.textContent).toBe(
			t("work.side.team.unmanagedOne", {
				agent: "bench-runner",
				server: SERVER,
			}),
		);
	});

	it("offers no Team tab for a server's agents that have a manager, were put at the top level or have ended, nor to an agent under another", () => {
		useAgentAttention.setState({ displayStates: { "s-old": "exited" } });
		const onTheServer = [
			onServer("s-lead", "server-lead"),
			onServer("s-bench", "bench-runner", {
				runParent: { agentId: "s-lead" },
			}),
			onServer("s-top", "kept-on-top", { managerChoice: { topLevel: true } }),
			onServer("s-old", "old-run"),
		];
		useStore.setState({ agents: [localLead, localWorker, ...onTheServer] });
		const withoutTeam = [
			t("work.side.tab.work"),
			t("work.side.tab.files"),
			t("work.side.tab.about"),
		];
		const { rerender } = renderTeam(localWorker);
		expect(tabs()).toEqual(withoutTeam);

		// The server's own lead has no manager: only it is offered.
		act(() => useStore.setState({ agents: [localLead, ...onTheServer] }));
		rerender(
			<TooltipProvider>
				<WorkSide
					agent={localLead}
					tab="team"
					onSelectTab={() => {}}
					onClose={() => {}}
				/>
			</TooltipProvider>,
		);
		expect(teamPanel()?.querySelector("p")?.textContent).toBe(
			t("work.side.team.unmanagedOne", {
				agent: "server-lead",
				server: SERVER,
			}),
		);

		act(() =>
			useStore.setState({
				agents: [
					localLead,
					onServer("s-old", "old-run"),
					onServer("s-bench", "bench-runner", {
						managerChoice: { agentId: "s-old" },
					}),
				],
			}),
		);
		expect(tabs()).toEqual(withoutTeam);
	});

	it("keeps No jobs yet. where no server's agent lacks a manager", () => {
		render(<WorkSideTeam agent={localLead} />);
		expect(teamPanel()?.textContent).toBe(t("work.side.team.empty"));
	});
});
