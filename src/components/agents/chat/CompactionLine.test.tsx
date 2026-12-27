// @vitest-environment jsdom
import { setLang } from "@/lib/i18n";
import { WorkCompaction } from "@/components/work/WorkCompaction";
import { managedAgentFixture } from "@/test/agentFixtures";
import { sendNativeAgentPrompt } from "@/lib/ipc/dureAgentNativeInput";
import { useStore } from "@/store";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { ChatComposer } from "./ChatComposer";
import {
	CompactionToday,
	CompactionInMainConversation,
} from "./CompactionLine";
import { readCompaction } from "@/lib/ipc/dureCompaction";

vi.mock("@/lib/ipc/dureCompaction", () => ({ readCompaction: vi.fn() }));
beforeEach(() => setLang("en"));
const facts = {
	heldSeconds: 5400,
	figureSeconds: 5400,
	todaySeconds: 7800,
	todayCount: 6,
	showLine: true,
	episode: "one",
	untilMs: Date.now() + 1800000,
};
const command =
	"/compact Summarize briefly: the goal, decisions made, open tasks and files changed. Leave out the history, tool output and finished steps. Don't carry an earlier summary forward in full.";
const button = "Compact with a short summary";

afterEach(() => {
	cleanup();
	vi.resetAllMocks();
});

it.each([true, false])(
	"asks first, preserves typing and sends once, queued if busy (%s)",
	async (busy) => {
		vi.mocked(readCompaction).mockResolvedValue(facts);
		const session = chatComposerSessionFixture("claude");
		const queueMessage = vi.fn(async () => {});
		if (busy)
			session.activeTurn = { turnId: "active", clientMessageId: "request" };
		render(
			<ChatComposer session={{ ...session, queueMessage }} disabled={false} />,
		);
		const input = screen.getByRole<HTMLTextAreaElement>("textbox");
		fireEvent.change(input, { target: { value: "work in progress" } });
		expect(
			await screen.findByText(
				/This agent spent .* of the last 3 hours compacting its conversation instead of working\./,
			),
		).toBeTruthy();
		fireEvent.click(screen.getByText(button));
		expect(screen.getByRole("dialog").textContent).toContain(
			"The summary keeps the goal, open work and the files changed, and leaves out the other details of the conversation. The agent can't recall those details afterwards.",
		);
		fireEvent.click(screen.getByText("Don't compact"));
		expect(session.send).not.toHaveBeenCalled();
		expect(queueMessage).not.toHaveBeenCalled();
		fireEvent.click(screen.getByText(button));
		fireEvent.click(screen.getByText("Compact"));
		await waitFor(() =>
			expect(
				busy ? queueMessage : session.send,
			).toHaveBeenCalledExactlyOnceWith(command),
		);
		expect(busy ? session.send : queueMessage).not.toHaveBeenCalled();
		expect(input.value).toBe("work in progress");
		if (busy)
			expect(
				await screen.findByText(
					"Starts when the agent finishes its current turn.",
				),
			).toBeTruthy();
	},
);

it("hides for the episode and leaves the About row", async () => {
	vi.mocked(readCompaction).mockResolvedValue(facts);
	const session = chatComposerSessionFixture("claude");
	render(
		<>
			<ChatComposer session={session} disabled={false} />
			<CompactionToday profile="local" agentId="agent-1" />
		</>,
	);
	await screen.findByText(button);
	vi.mocked(readCompaction).mockResolvedValue({ ...facts, showLine: false });
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	await waitFor(() => expect(screen.queryByText(button)).toBeNull());
	expect(readCompaction).toHaveBeenCalledWith("local", "agent-1", "one");
	expect(
		screen.getByText(/Compacting today: 6 times · 2 h 10 min/),
	).toBeTruthy();
});

it("has no row for a day with no stops and no action on another provider", async () => {
	vi.mocked(readCompaction).mockResolvedValue({
		...facts,
		todayCount: 0,
		todaySeconds: 0,
	});
	render(
		<>
			<ChatComposer
				session={chatComposerSessionFixture("codex")}
				disabled={false}
			/>
			<CompactionToday profile="local" agentId="agent-1" />
		</>,
	);
	await waitFor(() => expect(readCompaction).toHaveBeenCalled());
	expect(screen.queryByText(/Compacting today/)).toBeNull();
	expect(screen.queryByText(button)).toBeNull();
});

vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	sendNativeAgentPrompt: vi.fn(),
}));

it("waits for the end of a terminal turn even after leaving Work", async () => {
	vi.mocked(readCompaction).mockResolvedValue(facts);
	const agent = managedAgentFixture({ provider: "claude" });
	const activity = (activity: "working" | "waiting") =>
		useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: {
					activity,
					lifecycle: "running",
					attention: "none",
					terminalEpoch: "terminal-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
				},
			},
		});
	activity("working");
	const { unmount } = render(<WorkCompaction agent={agent} profile="local" />);
	fireEvent.click(await screen.findByText(button));
	fireEvent.click(screen.getByText("Compact"));
	expect(sendNativeAgentPrompt).not.toHaveBeenCalled();
	await screen.findByText("Starts when the agent finishes its current turn.");
	unmount();
	act(() => {
		activity("waiting");
		activity("waiting");
	});
	await waitFor(() =>
		expect(sendNativeAgentPrompt).toHaveBeenCalledExactlyOnceWith(
			{
				agentId: agent.id,
				backendProfileId: "local",
				expectedTerminalEpoch: "terminal-1",
			},
			command,
		),
	);
});

it("keeps one line above the main box with a second chat open beside it", async () => {
	const session = chatComposerSessionFixture("claude");
	vi.mocked(readCompaction).mockResolvedValue(facts);
	render(
		<>
			<ChatComposer session={session} disabled={false} />
			<CompactionInMainConversation value>
				<ChatComposer session={session} disabled={false} />
			</CompactionInMainConversation>
		</>,
	);
	await screen.findByText(button);
	expect(screen.getAllByText(button)).toHaveLength(1);
});

it("removes yesterday's About row at local midnight", async () => {
	vi.useFakeTimers();
	try {
		vi.setSystemTime(new Date(2026, 5, 9, 23, 59, 55));
		vi.mocked(readCompaction)
			.mockResolvedValueOnce(facts)
			.mockResolvedValue(undefined);
		render(<CompactionToday profile="remote" agentId="child" />);
		await act(() => vi.advanceTimersByTimeAsync(0));
		expect(screen.getByText(/Compacting today/)).toBeTruthy();
		await act(() => vi.advanceTimersByTimeAsync(5000));
		expect(screen.queryByText(/Compacting today/)).toBeNull();
		expect(readCompaction).toHaveBeenCalledTimes(2);
	} finally {
		vi.useRealTimers();
	}
});

it.each([
	[0, ""],
	[1, "In that time it got 18 messages: 18 from roadmap-2662."],
	[2, "In that time it got 29 messages: 18 from roadmap-2662 and 11 from you."],
	[
		4,
		"In that time it got 42 messages: 18 from roadmap-2662, 11 from you and 13 from 2 other agents.",
	],
] as const)(
	"shows the frequent line and %i senders without an action",
	async (n, expected) => {
		const senders = [
			{ name: "roadmap-2662", count: 18 },
			{ count: 11 },
			{ name: "ops", count: 7 },
			{ name: "reviews", count: 6 },
		].slice(0, n);
		vi.mocked(readCompaction).mockResolvedValue({
			...facts,
			showLine: false,
			line: "often",
			long: true,
			compactionCount: 7,
			toldAgent: true,
			senders,
			messageCount: senders.reduce((sum, s) => sum + s.count, 0),
		});
		render(
			<ChatComposer
				session={chatComposerSessionFixture("claude")}
				disabled={false}
			/>,
		);
		await screen.findByText(
			"Compacted 7 times in the last 3 hours, for 1 h 30 min in all. It may have too much to do, so Dure told it.",
		);
		if (expected) expect(screen.getByText(expected)).toBeTruthy();
		else expect(screen.queryByText(/In that time/)).toBeNull();
		expect(screen.queryByText(button)).toBeNull();
	},
);

it("only claims the agent was told after acceptance, and omits zero time in About", async () => {
	vi.mocked(readCompaction).mockResolvedValue({
		...facts,
		todaySeconds: 0,
		showLine: false,
		line: "messages",
		messageCount: 52,
		senders: [{ count: 52 }],
		toldAgent: false,
	});
	render(
		<>
			<ChatComposer
				session={chatComposerSessionFixture("codex")}
				disabled={false}
			/>
			<CompactionToday profile="local" agentId="agent-1" />
		</>,
	);
	await screen.findByText(
		"Got 52 messages in the last 3 hours. It may have too much to do.",
	);
	expect(screen.getByText("52 from you.")).toBeTruthy();
	expect(screen.getByText("Compacting today: 6 times")).toBeTruthy();
	expect(screen.queryByText(button)).toBeNull();
	vi.mocked(readCompaction).mockResolvedValue({ ...facts, showLine: false });
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	await waitFor(() => expect(screen.queryByText(/Got 52/)).toBeNull());
});

it("drops a waiting command if the terminal was replaced", async () => {
	const { compactNative } = await import("@/lib/agents/chat/compactNative");
	const agent = managedAgentFixture({ provider: "claude" });
	const runtime = {
		activity: "working",
		lifecycle: "running",
		attention: "none",
		terminalEpoch: "before",
		revision: "1",
		observedThroughOutputSeq: "1",
		source: "provider_event",
	} as const;
	useStore.setState({
		sessionAgentRuntimeState: { [agent.sessionId]: runtime },
	});
	const result = compactNative(agent, "local", runtime, command);
	useStore.setState({
		sessionAgentRuntimeState: {
			[agent.sessionId]: { ...runtime, terminalEpoch: "after" },
		},
	});
	await expect(result).rejects.toThrow("agent_runtime_native_changed");
	expect(sendNativeAgentPrompt).not.toHaveBeenCalled();
});
