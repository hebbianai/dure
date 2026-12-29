// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationRow } from "@/components/work/WorkConversationRow";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkUnfinishedBar } from "@/components/work/WorkUnfinishedBar";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useAgentUnfinished } from "@/lib/agents/agentUnfinishedStore";
import { useUntoldAgents } from "@/lib/hub/modelOffers";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { AgentUnfinishedV1 } from "@/lib/ipc/dureAgentUnfinished";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { unfinishedKey } from "@/lib/work/unfinishedKey";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";

const writeFirstMock = vi.fn();
vi.mock("@/lib/work/writeFirst", () => ({
	writeFirst: (...args: unknown[]) => writeFirstMock(...args),
}));

const resumeFromWorkMock = vi.fn();
vi.mock("@/components/work/useWorkResume", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/components/work/useWorkResume")>();
	return {
		...actual,
		resumeFromWork: (...args: unknown[]) => resumeFromWorkMock(...args),
	};
});

const inspectAgentWorktreeMock = vi.fn();
vi.mock("@/lib/sessions/managed/agentWorktreeInspection", () => ({
	inspectAgentWorktree: (...args: unknown[]) =>
		inspectAgentWorktreeMock(...args),
}));

const showErrorToastMock = vi.fn();
vi.mock("@/lib/toast", () => ({
	showErrorToast: (...args: unknown[]) => showErrorToastMock(...args),
}));

const nativeRehostApplyingMock = vi.fn((..._args: unknown[]) => false);
vi.mock("@/lib/agents/terminalLaunchPresentation", () => ({
	useNativeRehostApplying: (...args: unknown[]) =>
		nativeRehostApplyingMock(...args),
}));

const dismissIpcMock = vi.fn();
vi.mock("@/lib/ipc/dureAgentUnfinished", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/ipc/dureAgentUnfinished")>();
	return {
		...actual,
		dismissAgentUnfinished: (...args: unknown[]) => dismissIpcMock(...args),
	};
});

function sampleUnfinished(
	overrides: Partial<AgentUnfinishedV1> = {},
): AgentUnfinishedV1 {
	return {
		agentId: "agent-1",
		episode: "rest:term:ep1:1",
		trigger: "stopped",
		worktree: {
			uncommittedFiles: 4,
			unpushedCommits: 0,
		},
		lastSentence: "Ran out of turns before committing.",
		observedAtMs: 1_700_000_000_000,
		...overrides,
	};
}

function rowFixture(
	agentId: string,
	session: "live" | "ended" = "ended",
): WorkRow {
	const app = managedAgentFixture({ id: agentId, name: "auth-refactor" });
	return {
		key: `local ${agentId}`,
		waits: false,
		atMs: 1_700_000_000_000,
		agent: {
			id: agentId,
			profile: LOCAL_BACKEND_PROFILE,
			managed: false,
			leads: false,
			needsPerson: false,
			session,
			app,
		},
	};
}

describe("WorkUnfinishedBar and WorkConversationRow unfinished states", () => {
	beforeAll(async () => {
		await ensureLangLoaded("en");
		setLang("en");
	});

	beforeEach(() => {
		writeFirstMock.mockReset();
		dismissIpcMock.mockReset();
		resumeFromWorkMock.mockReset();
		inspectAgentWorktreeMock.mockReset();
		inspectAgentWorktreeMock.mockResolvedValue("present");
		showErrorToastMock.mockReset();
		nativeRehostApplyingMock.mockReset();
		nativeRehostApplyingMock.mockReturnValue(false);
		useUntoldAgents.setState({});
		useStore.setState({ agents: [], projects: [] });
		useAgentAttention.setState({
			displayStates: {},
			waitsForLead: {},
			restingSince: {},
			restingAfterFailure: {},
		});
		useAgentUnfinished.setState({
			items: {},
			dismissing: {},
			dismissError: {},
		});
	});

	afterEach(() => {
		cleanup();
	});

	it("renders neutral bar with stopped headline, worktree detail, last sentence, Go on, and It's fine", async () => {
		const entry = sampleUnfinished();
		useAgentUnfinished
			.getState()
			.applyBatch(LOCAL_BACKEND_PROFILE, ["agent-1"], new Map([["agent-1", entry]]));

		writeFirstMock.mockResolvedValue({ taken: true });
		dismissIpcMock.mockResolvedValue(true);

		render(
			<WorkUnfinishedBar profile={LOCAL_BACKEND_PROFILE} agentId="agent-1" />,
		);

		const status = screen.getByRole("status");
		expect(status.textContent).toContain("Stopped without a result");
		expect(status.textContent).toContain("4 changed files not committed");
		expect(
			screen.getByText(/Ran out of turns before committing\./),
		).toBeTruthy();

		const goOnBtn = screen.getByRole<HTMLButtonElement>("button", { name: "Go on" });
		fireEvent.click(goOnBtn);
		await waitFor(() => {
			expect(writeFirstMock).toHaveBeenCalledTimes(1);
			expect(goOnBtn.disabled).toBe(true);
		});

		const dismissBtn = screen.getByRole("button", { name: "It's fine" });
		fireEvent.click(dismissBtn);
		await waitFor(() => {
			expect(dismissIpcMock).toHaveBeenCalledWith(
				LOCAL_BACKEND_PROFILE,
				"agent-1",
				"rest:term:ep1:1",
			);
			expect(screen.queryByRole("status")).toBeNull();
		});
	});

	it("resumes a stopped managed agent before sending Go on, and re-enables with alert if resume fails", async () => {
		const app = managedAgentFixture({ id: "agent-stopped", name: "auth-fix" });
		useStore.setState({ agents: [app] });
		useAgentAttention.setState({ displayStates: { "agent-stopped": "exited" } });
		useAgentUnfinished.getState().applyBatch(
			LOCAL_BACKEND_PROFILE,
			["agent-stopped"],
			new Map([
				[
					"agent-stopped",
					sampleUnfinished({
						agentId: "agent-stopped",
						episode: "rest:term:stopped-1:0",
						trigger: "stopped",
					}),
				],
			]),
		);

		resumeFromWorkMock.mockRejectedValueOnce(new Error("host offline"));
		render(
			<WorkUnfinishedBar
				profile={LOCAL_BACKEND_PROFILE}
				agentId="agent-stopped"
			/>,
		);

		const goOnBtn = screen.getByRole<HTMLButtonElement>("button", {
			name: "Go on",
		});
		fireEvent.click(goOnBtn);
		await waitFor(() => {
			expect(resumeFromWorkMock).toHaveBeenCalledWith(app);
			expect(screen.getByRole("alert")).toBeTruthy();
		});
		expect(writeFirstMock).not.toHaveBeenCalled();
		expect(goOnBtn.disabled).toBe(false);

		resumeFromWorkMock.mockResolvedValueOnce(undefined);
		writeFirstMock.mockResolvedValueOnce({ taken: true });
		fireEvent.click(goOnBtn);
		await waitFor(() => {
			expect(resumeFromWorkMock).toHaveBeenCalledTimes(2);
			expect(writeFirstMock).toHaveBeenCalledTimes(1);
			expect(goOnBtn.disabled).toBe(true);
		});
	});

	it("surfaces toast and noteUntold if Go on resumes, the bar disappears, and the message is refused", async () => {
		const app = managedAgentFixture({ id: "agent-untold", name: "auth-fix" });
		useStore.setState({ agents: [app] });
		useAgentAttention.setState({
			displayStates: { "agent-untold": "exited" },
		});
		useAgentUnfinished.getState().applyBatch(
			LOCAL_BACKEND_PROFILE,
			["agent-untold"],
			new Map([
				[
					"agent-untold",
					sampleUnfinished({
						agentId: "agent-untold",
						episode: "rest:term:untold-1:0",
						trigger: "stopped",
					}),
				],
			]),
		);

		resumeFromWorkMock.mockImplementationOnce(async () => {
			// Resuming clears the unfinished notice and unmounts the bar before
			// the follow-up message settles.
			useAgentUnfinished
				.getState()
				.applyBatch(LOCAL_BACKEND_PROFILE, ["agent-untold"], new Map());
			useAgentAttention.setState({
				displayStates: { "agent-untold": "waiting" },
			});
		});
		writeFirstMock.mockResolvedValueOnce({
			taken: false,
			notice: { reason: "frozen" },
		});

		render(
			<WorkUnfinishedBar
				profile={LOCAL_BACKEND_PROFILE}
				agentId="agent-untold"
			/>,
		);

		fireEvent.click(screen.getByRole("button", { name: "Go on" }));
		await waitFor(() => {
			expect(showErrorToastMock).toHaveBeenCalledTimes(1);
			expect(useUntoldAgents.getState()["agent-untold"]).toBe(true);
		});
	});

	it("disables Go on while an account or settings change is being applied", () => {
		const app = managedAgentFixture({ id: "agent-rehost", name: "auth-fix" });
		useStore.setState({ agents: [app] });
		nativeRehostApplyingMock.mockReturnValue(true);
		useAgentUnfinished.getState().applyBatch(
			LOCAL_BACKEND_PROFILE,
			["agent-rehost"],
			new Map([
				[
					"agent-rehost",
					sampleUnfinished({
						agentId: "agent-rehost",
						episode: "rest:term:rehost-1:0",
						trigger: "stopped",
					}),
				],
			]),
		);

		render(
			<WorkUnfinishedBar
				profile={LOCAL_BACKEND_PROFILE}
				agentId="agent-rehost"
			/>,
		);

		const goOnBtn = screen.getByRole<HTMLButtonElement>("button", {
			name: "Go on",
		});
		expect(goOnBtn.disabled).toBe(true);
		fireEvent.click(goOnBtn);
		expect(resumeFromWorkMock).not.toHaveBeenCalled();
		expect(writeFirstMock).not.toHaveBeenCalled();
	});

	it("keeps the bar visible and announces localized error if dismissal fails", async () => {
		useAgentUnfinished
			.getState()
			.applyBatch(
				LOCAL_BACKEND_PROFILE,
				["agent-2"],
				new Map([
					[
						"agent-2",
						sampleUnfinished({
							agentId: "agent-2",
							episode: "rest:chat:turn-2",
							trigger: "ended",
							worktree: undefined,
							cause: "no_completed_turn",
							lastSentence: undefined,
						}),
					],
				]),
			);
		dismissIpcMock.mockRejectedValue(new Error("backend busy"));

		render(
			<WorkUnfinishedBar profile={LOCAL_BACKEND_PROFILE} agentId="agent-2" />,
		);

		expect(screen.getByRole("status").textContent).toContain(
			"Ended without a result",
		);
		expect(screen.getByRole("status").textContent).toContain(
			"no completed turn",
		);

		fireEvent.click(screen.getByRole("button", { name: "It's fine" }));
		await waitFor(() => {
			expect(screen.getByRole("alert").textContent).toContain(
				"Couldn't dismiss this notice. Try again.",
			);
		});
		expect(
			useAgentUnfinished.getState().items[
				unfinishedKey(LOCAL_BACKEND_PROFILE, "agent-2")
			],
		).toBeDefined();
	});

	it("shows unfinished summary on quiet/stopped Work rows without overriding working state", () => {
		const row = rowFixture("agent-1", "ended");
		useStore.setState({ agents: [row.agent!.app] });
		useAgentAttention.setState({ displayStates: { "agent-1": "exited" } });
		useAgentUnfinished
			.getState()
			.applyBatch(
				LOCAL_BACKEND_PROFILE,
				["agent-1"],
				new Map([
					[
						"agent-1",
						sampleUnfinished({
							trigger: "stopped",
							worktree: {
								uncommittedFiles: 0,
								unpushedCommits: 2,
								branch: "agent/auth",
							},
						}),
					],
				]),
			);

		const menu = {
			names: [],
			choices: {
				sections: {},
				customSections: [],
				unread: {},
				hidden: {},
				folded: {},
			},
			shortId: (id: string) => id,
		};

		const { rerender } = render(
			<TooltipProvider>
				<WorkConversationRow
					row={row}
					menu={menu}
					under={false}
					pinMark={false}
					markedUnread={false}
					selected={false}
				/>
			</TooltipProvider>,
		);

		const stateLine = screen.getByText(
			(_content, node) =>
				node?.tagName === "SPAN" &&
				node.className.includes("text-meta") &&
				node.textContent ===
					"Stopped without a result · 2 commits not pushed on agent/auth",
		);
		// Unfinished row state wraps whole (never clamped or truncated) and keeps
		// branch segments unbroken between slashes.
		expect(stateLine.className).not.toContain("line-clamp-2");
		expect(stateLine.className).not.toContain("truncate");
		expect(
			[...stateLine.querySelectorAll("span")].map((span) => span.textContent),
		).toEqual(["agent/", "auth"]);

		// When the agent resumes working, the active Working state takes precedence.
		const liveRow = rowFixture("agent-1", "live");
		useStore.setState({ agents: [liveRow.agent!.app] });
		useAgentAttention.setState({ displayStates: { "agent-1": "working" } });
		rerender(
			<TooltipProvider>
				<WorkConversationRow
					row={liveRow}
					menu={menu}
					under={false}
					pinMark={false}
					markedUnread={false}
					selected={false}
				/>
			</TooltipProvider>,
		);
		expect(
			screen.queryByText(
				(_content, node) =>
					node?.tagName === "SPAN" &&
					node.textContent ===
						"Stopped without a result · 2 commits not pushed on agent/auth",
			),
		).toBeNull();
	});
});
