// @vitest-environment jsdom
import { focusByKeyboard } from "@/test/keyboardFocus";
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
import { CompactionFacts } from "@/components/work/WorkSideFacts";
import { CompactionInMainConversation } from "./CompactionLine";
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
		const sentence = await screen.findByText(/This agent spent/);
		expect(sentence.textContent).toBe(
			"This agent spent 1\u00a0h\u00a030\u00a0min of the last 3 hours compacting its conversation instead of working.",
		);
		expect(sentence.querySelector(".whitespace-nowrap")?.textContent).toBe(
			"1\u00a0h\u00a030\u00a0min",
		);
		const action = screen.getByRole("button", { name: button });
		expect(action.dataset.variant).toBe("outline");
		expect(action.dataset.size).toBe("xs");
		expect(sentence.contains(action)).toBe(false);
		expect(action.parentElement?.classList.contains("flex-col")).toBe(true);
		fireEvent.click(action);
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

it("aligns the chat pane notice with transcript text at both container widths", async () => {
	vi.mocked(readCompaction).mockResolvedValue(facts);
	render(
		<ChatComposer
			session={chatComposerSessionFixture("claude")}
			disabled={false}
		/>,
	);
	const line = (await screen.findByText(button)).closest(
		'[data-slot="compaction-line"]',
	);
	expect(line?.classList.contains("pl-2.5")).toBe(true);
	expect(line?.classList.contains("@2xl/chat:pl-4")).toBe(true);
});

it("hides for the episode and leaves the About row", async () => {
	vi.mocked(readCompaction).mockResolvedValue(facts);
	const session = chatComposerSessionFixture("claude");
	render(
		<>
			<ChatComposer session={session} disabled={false} />
			<CompactionFacts profile="local" agentId="agent-1" />
		</>,
	);
	await screen.findByText(button);
	vi.mocked(readCompaction).mockResolvedValue({ ...facts, showLine: false });
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	await waitFor(() => expect(screen.queryByText(button)).toBeNull());
	expect(readCompaction).toHaveBeenCalledWith("local", "agent-1", "one");
	expect(screen.getByText(/6 times · 2 h 10 min/)).toBeTruthy();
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
			<CompactionFacts profile="local" agentId="agent-1" />
		</>,
	);
	await waitFor(() => expect(readCompaction).toHaveBeenCalled());
	expect(screen.queryByText(/Compacted today/)).toBeNull();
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
	const action = await screen.findByText(button);
	const line = action.closest('[data-slot="compaction-line"]');
	expect(line?.classList.contains("pl-8.5")).toBe(true);
	expect(line?.classList.contains("@2xl/chat:pl-7.5")).toBe(true);
	fireEvent.click(action);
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
		render(<CompactionFacts profile="remote" agentId="child" />);
		await act(() => vi.advanceTimersByTimeAsync(0));
		expect(screen.getByText(/Compacted today/)).toBeTruthy();
		await act(() => vi.advanceTimersByTimeAsync(5000));
		expect(screen.queryByText(/Compacted today/)).toBeNull();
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
	"shows %i senders only in the keyboard tooltip of the frequent line",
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
		const line = await screen.findByText(
			"This agent compacted 7 times in the last 3 hours, 1 h 30 min in all. Dure suggested it hand off part of its work.",
		);
		expect(
			line.closest('[data-slot="compaction-line"]')?.textContent,
		).not.toContain("roadmap-2662");
		expect(line.classList.contains("text-pretty")).toBe(true);
		expect(screen.queryByRole("tooltip")).toBeNull();
		if (expected) {
			expect(line.tabIndex).toBe(0);
			focusByKeyboard(line);
			const tip = await screen.findByRole("tooltip");
			expect(tip.textContent).toBe(expected);
			expect(tip.querySelector(".inline-block")?.textContent).toMatch(
				/^18 from roadmap-2662[.,]?$/,
			);
		} else expect(line.tabIndex).toBe(-1);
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
			<CompactionFacts profile="local" agentId="agent-1" />
		</>,
	);
	const line = await screen.findByText(
		"This agent got 52 messages in the last 3 hours.",
	);
	expect(line.textContent).not.toContain("Dure");
	focusByKeyboard(line);
	expect((await screen.findByRole("tooltip")).textContent).toBe("52 from you.");
	expect(
		screen.getByText("Messages, last 3 hours").nextElementSibling?.textContent,
	).toBe("52");
	expect(screen.getByText("6 times")).toBeTruthy();
	expect(screen.queryByText(button)).toBeNull();
	vi.mocked(readCompaction).mockResolvedValue({ ...facts, showLine: false });
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	await waitFor(() => expect(screen.queryByText(/got 52/)).toBeNull());
});

it("keeps the rolling message fact when no compaction happened today", async () => {
	vi.mocked(readCompaction).mockResolvedValue({
		...facts,
		showLine: false,
		todayCount: 0,
		todaySeconds: 0,
		messageCount: 2,
		senders: [{ name: "Billing export", count: 2 }],
	});
	render(<CompactionFacts profile="remote" agentId="agent-1" />);
	expect(
		(await screen.findByText("Messages, last 3 hours")).nextElementSibling
			?.textContent,
	).toBe("2");
	expect(
		screen.getByText("Billing export").nextElementSibling?.textContent,
	).toBe("2");
	expect(screen.queryByText("Compacted today")).toBeNull();
});

const longSender =
	"Billing export and reconciliation for international accounts";
it.each([
	{
		kind: "three senders including the person and a long name",
		senders: [
			{ count: 19 },
			{ name: longSender, count: 24 },
			{ name: "ops", count: 9 },
		],
		rows: [
			[longSender, "24"],
			["You", "19"],
			["ops", "9"],
		],
	},
	{
		kind: "five senders with the last two combined",
		senders: [
			{ name: "extra", count: 4 },
			{ count: 19 },
			{ name: "ops", count: 6 },
			{ name: "billing", count: 18 },
			{ name: "review", count: 5 },
		],
		rows: [
			["You", "19"],
			["billing", "18"],
			["ops", "6"],
			["2 others", "9"],
		],
	},
	{
		kind: "unknown and unregistered deliveries with the remaining sender",
		senders: [
			{ name: "billing", count: 24 },
			{ name: "unregistered", count: 6 },
			{ count: 10 },
			{ name: "ops", count: 5 },
			{ name: "review", count: 4 },
		],
		rows: [
			["billing", "24"],
			["You", "10"],
			["ops", "5"],
			["Others", "13"],
		],
	},
	{ kind: "only unknown senders", senders: [], rows: [["Others", "52"]] },
])("lists $kind below the About message total", async ({ senders, rows }) => {
	vi.mocked(readCompaction).mockResolvedValue({
		...facts,
		messageCount: 52,
		senders,
	});
	render(
		<dl>
			<CompactionFacts profile="local" agentId="agent-1" />
		</dl>,
	);
	const total = (await screen.findByText("Messages, last 3 hours"))
		.parentElement!;
	expect(total.querySelector("dd")?.textContent).toBe("52");
	const details = Array.from(total.parentElement!.children).slice(2);
	expect(
		details.map((row) => [
			row.querySelector("dt")?.textContent,
			row.querySelector("dd")?.textContent,
		]),
	).toEqual(rows);
	for (const row of details) {
		expect(row.classList.contains("text-meta")).toBe(true);
		expect(row.querySelector("dt")?.classList.contains("wrap-anywhere")).toBe(
			true,
		);
		expect(row.querySelector("dd")?.classList.contains("shrink-0")).toBe(true);
	}
});

it("wraps a Korean sender by words even in an English window", async () => {
	const name = "해외 거래처 결제 내역 내보내기 및 월별 청구서 검토";
	vi.mocked(readCompaction).mockResolvedValue({
		...facts,
		messageCount: 7,
		senders: [{ name, count: 7 }],
	});
	render(<CompactionFacts profile="local" agentId="agent-1" />);
	const sender = await screen.findByText(name);
	expect(sender.lang).toBe("ko");
	expect(sender.nextElementSibling?.textContent).toBe("7");
});

it("shows a known zero message count without sender details", async () => {
	vi.mocked(readCompaction).mockResolvedValue({
		...facts,
		messageCount: 0,
		senders: [],
	});
	render(<CompactionFacts profile="remote" agentId="agent-1" />);
	const row = (await screen.findByText("Messages, last 3 hours")).parentElement;
	expect(row?.querySelector("dd")?.textContent).toBe("0");
	expect(row?.querySelectorAll("dd")).toHaveLength(1);
});

it("refreshes the message count at the next window boundary even when hidden", async () => {
	vi.useFakeTimers();
	try {
		vi.mocked(readCompaction)
			.mockResolvedValueOnce({
				...facts,
				showLine: false,
				messageCount: 52,
				untilMs: Date.now() + 3000,
			})
			.mockResolvedValue({ ...facts, showLine: false, messageCount: 51 });
		render(<CompactionFacts profile="remote" agentId="agent-1" />);
		await act(() => vi.advanceTimersByTimeAsync(0));
		expect(screen.getByText("52")).toBeTruthy();
		await act(() => vi.advanceTimersByTimeAsync(3000));
		expect(screen.getByText("51")).toBeTruthy();
	} finally {
		vi.useRealTimers();
	}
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
