import { openWorkRow } from "@/lib/work/openWorkRow";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
// @vitest-environment jsdom
import { focusByKeyboard } from "@/test/keyboardFocus";
import { refreshAgentLoad } from "@/lib/agents/agentLoad";
import { setLang } from "@/lib/i18n";
import { WorkAgentLoad } from "@/components/work/WorkAgentLoad";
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
import { AgentLoadFacts } from "@/components/work/WorkSideFacts";
import { AgentLoadLine, NativeAgentLoad, AgentLoadInMainConversation } from "./AgentLoadLine";
import { reduceAgentContext } from "@/lib/ipc/dureAgentContext";
import { readAgentLoad } from "@/lib/ipc/dureAgentLoad";

vi.mock("@/lib/ipc/dureAgentLoad", () => ({
	readAgentLoad: vi.fn(),
}));
vi.mock("@/lib/ipc/dureAgentContext", () => ({
	reduceAgentContext: vi.fn(),
}));
beforeEach(() => setLang("en"));
const facts = {
	heldUpSeconds: 5400,
	todayHeldUpSeconds: 7800,
	todayCompactionCount: 6,
	line: "long" as const,
	episode: "one",
	untilMs: Date.now() + 1800000,
};
const command =
	"/compact Summarize briefly: the goal, decisions made, open tasks and files changed. Leave out the history, tool output and finished steps. Don't carry an earlier summary forward in full.";
const button = "Compact with a short summary";

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	vi.resetAllMocks();
});

it.each([true, false])(
	"asks first, preserves typing and sends once, queued if busy (%s)",
	async (busy) => {
		vi.mocked(readAgentLoad).mockResolvedValue(facts);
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
		const line = action.closest('[data-slot="agent-load-line"]');
		expect(line?.classList.contains("pl-2.5")).toBe(true);
		expect(line?.classList.contains("@2xl/chat:pl-4")).toBe(true);
		expect(action.dataset.variant).toBe("outline");
		expect(action.dataset.size).toBe("xs");
		expect(sentence.contains(action)).toBe(false);
		expect(action.parentElement?.classList.contains("flex-wrap")).toBe(true);
		expect(screen.queryByText("Start fresh with a handover")).toBeNull();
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

it("hides for the episode and leaves the About row", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue(facts);
	const session = chatComposerSessionFixture("claude");
	render(
		<>
			<ChatComposer session={session} disabled={false} />
			<AgentLoadFacts profile="local" agentId="agent-1" />
		</>,
	);
	await screen.findByText(button);
	vi.mocked(readAgentLoad).mockResolvedValue({ ...facts, line: undefined });
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	await waitFor(() => expect(screen.queryByText(button)).toBeNull());
	expect(readAgentLoad).toHaveBeenCalledWith("local", "agent-1", "one");
	expect(screen.getByText(/6 times · 2 h 10 min/)).toBeTruthy();
});

it("has no row for a day with no stops and no action on another provider", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		todayCompactionCount: 0,
		todayHeldUpSeconds: 0,
	});
	render(
		<>
			<ChatComposer
				session={chatComposerSessionFixture("codex")}
				disabled={false}
			/>
			<AgentLoadFacts profile="local" agentId="agent-1" />
		</>,
	);
	await waitFor(() => expect(readAgentLoad).toHaveBeenCalled());
	expect(screen.queryByText(/Compacted today/)).toBeNull();
	expect(screen.queryByText(button)).toBeNull();
});

vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	sendNativeAgentPrompt: vi.fn(),
}));

it("waits for the end of a terminal turn even after leaving Work", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue(facts);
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
	const { unmount } = render(<WorkAgentLoad agent={agent} profile="local" />);
	const action = await screen.findByText(button);
	const line = action.closest('[data-slot="agent-load-line"]');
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
	vi.mocked(readAgentLoad).mockResolvedValue(facts);
	render(
		<>
			<ChatComposer session={session} disabled={false} />
			<AgentLoadInMainConversation value>
				<ChatComposer session={session} disabled={false} />
			</AgentLoadInMainConversation>
		</>,
	);
	await screen.findByText(button);
	expect(screen.getAllByText(button)).toHaveLength(1);
});

it("removes yesterday's About row at local midnight", async () => {
	vi.useFakeTimers();
	try {
		vi.setSystemTime(new Date(2026, 5, 9, 23, 59, 55));
		vi.mocked(readAgentLoad)
			.mockResolvedValueOnce(facts)
			.mockResolvedValue(undefined);
		render(<AgentLoadFacts profile="remote" agentId="child" />);
		await act(() => vi.advanceTimersByTimeAsync(0));
		expect(screen.getByText(/Compacted today/)).toBeTruthy();
		await act(() => vi.advanceTimersByTimeAsync(5000));
		expect(screen.queryByText(/Compacted today/)).toBeNull();
		expect(readAgentLoad).toHaveBeenCalledTimes(2);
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
			{ kind: "agent" as const, name: "roadmap-2662", count: 18 },
			{ kind: "person" as const, count: 11 },
			{ kind: "agent" as const, name: "ops", count: 7 },
			{ kind: "agent" as const, name: "reviews", count: 6 },
		].slice(0, n);
		vi.mocked(readAgentLoad).mockResolvedValue({
			...facts,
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
			line.closest('[data-slot="agent-load-line"]')?.textContent,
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
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		todayHeldUpSeconds: 0,
		line: "messages",
		messageCount: 52,
		senders: [{ kind: "person" as const, count: 52 }],
		toldAgent: false,
	});
	render(
		<>
			<ChatComposer
				session={chatComposerSessionFixture("codex")}
				disabled={false}
			/>
			<AgentLoadFacts profile="local" agentId="agent-1" />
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
	vi.mocked(readAgentLoad).mockResolvedValue({ ...facts, line: undefined });
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	await waitFor(() => expect(screen.queryByText(/got 52/)).toBeNull());
});

const koreanSender = "해외 거래처 결제 내역 내보내기 및 월별 청구서 검토";
const longSender =
	"Billing export and reconciliation for international accounts";
it.each([
	{
		kind: "one sender when no compaction happened today",
		todayCompactionCount: 0,
		messageCount: 2,
		senders: [{ kind: "agent" as const, name: "Billing export", count: 2 }],
		rows: [["Billing export", "2"]],
	},
	{
		kind: "a long Korean name in an English window",
		messageCount: 7,
		senders: [{ kind: "agent" as const, name: koreanSender, count: 7 }],
		rows: [[koreanSender, "7"]],
	},
	{
		kind: "no senders for a known zero total",
		messageCount: 0,
		senders: [],
		rows: [],
	},
	{
		kind: "three senders including the person and a long name",
		senders: [
			{ kind: "person" as const, count: 19 },
			{ kind: "agent" as const, name: longSender, count: 24 },
			{ kind: "agent" as const, name: "ops", count: 9 },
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
			{ kind: "agent" as const, name: "extra", count: 4 },
			{ kind: "person" as const, count: 19 },
			{ kind: "agent" as const, name: "ops", count: 6 },
			{ kind: "agent" as const, name: "billing", count: 18 },
			{ kind: "agent" as const, name: "review", count: 5 },
		],
		rows: [
			["You", "19"],
			["billing", "18"],
			["ops", "6"],
			["2 others", "9"],
		],
	},
	{
		kind: "unknown deliveries with the remaining sender",
		senders: [
			{ kind: "agent" as const, name: "billing", count: 24 },
			{ kind: "person" as const, count: 10 },
			{ kind: "agent" as const, name: "ops", count: 5 },
			{ kind: "agent" as const, name: "review", count: 4 },
		],
		rows: [
			["billing", "24"],
			["You", "10"],
			["ops", "5"],
			["1 other", "4"],
			["No sender named", "9"],
		],
	},
	{ kind: "only unknown senders", senders: [], rows: [["No sender named", "52"]] },
])(
	"lists $kind below the About message total",
	async ({
		senders,
		rows,
		messageCount = 52,
		todayCompactionCount = facts.todayCompactionCount,
	}) => {
		vi.mocked(readAgentLoad).mockResolvedValue({
			...facts,
			line: undefined,
			todayCompactionCount,
			todayHeldUpSeconds: todayCompactionCount ? facts.todayHeldUpSeconds : 0,
			messageCount,
			senders,
		});
		render(
			<dl>
				<AgentLoadFacts profile="remote" agentId="agent-1" />
			</dl>,
		);
		const total = (await screen.findByText("Messages, last 3 hours"))
			.parentElement!;
		expect(total.querySelectorAll("dd")).toHaveLength(1);
		expect(total.querySelector("dd")?.textContent).toBe(String(messageCount));
		expect(total.previousElementSibling?.querySelector("dt")?.textContent).toBe(
			todayCompactionCount ? "Compacted today" : undefined,
		);
		const details = Array.from(total.parentElement!.children).slice(
			todayCompactionCount ? 2 : 1,
		);
		expect(
			details.map((row) => [
				row.querySelector("dt")?.textContent,
				row.querySelector("dd")?.textContent,
			]),
		).toEqual(rows);
		for (const row of details) {
			const name = row.querySelector("dt");
			if (name?.textContent === koreanSender) expect(name.lang).toBe("ko");
			expect(row.classList.contains("text-meta")).toBe(true);
			expect(name?.classList.contains("wrap-anywhere")).toBe(true);
			expect(row.querySelector("dd")?.classList.contains("shrink-0")).toBe(
				true,
			);
		}
	},
);

it("refreshes the message count at the next window boundary even when hidden", async () => {
	vi.useFakeTimers();
	try {
		vi.mocked(readAgentLoad)
			.mockResolvedValueOnce({
				...facts,
				line: undefined,
				messageCount: 52,
				untilMs: Date.now() + 3000,
			})
			.mockResolvedValue({ ...facts, line: undefined, messageCount: 51 });
		render(<AgentLoadFacts profile="remote" agentId="agent-1" />);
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

it("offers a handover before compact only when supported and asks before starting", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({ ...facts, canHandover: true });
	vi.mocked(reduceAgentContext).mockResolvedValue({ state: "writing" });
	render(
		<ChatComposer
			session={chatComposerSessionFixture("claude")}
			disabled={false}
		/>,
	);
	const start = await screen.findByText("Start fresh with a handover");
	expect(start.nextElementSibling?.textContent).toBe(button);
	fireEvent.click(start);
	expect(screen.getByText("Start a fresh conversation?")).toBeTruthy();
	fireEvent.click(screen.getByText("Keep this conversation"));
	expect(reduceAgentContext).not.toHaveBeenCalled();
	fireEvent.click(start);
	fireEvent.click(screen.getByText("Start fresh"));
	expect(await screen.findByText("Writing a handover…")).toBeTruthy();
	expect(reduceAgentContext).toHaveBeenCalledTimes(1);
	expect(screen.queryByText(button)).toBeNull();
	vi.mocked(readAgentLoad).mockResolvedValue(undefined);
	act(() => refreshAgentLoad("local", undefined));
	await waitFor(() =>
		expect(screen.queryByText("Writing a handover…")).toBeNull(),
	);
});

it.each(["often", "messages"] as const)(
	"never offers actions for %s",
	async (line) => {
		vi.mocked(readAgentLoad).mockResolvedValue({
			...facts,
			canHandover: true,
			line,
			messageCount: 55,
			compactionCount: 8,
		});
		render(
			<ChatComposer
				session={chatComposerSessionFixture("claude")}
				disabled={false}
			/>,
		);
		await screen.findByRole("button", { name: "Hide" });
		expect(screen.queryByText("Start fresh with a handover")).toBeNull();
		expect(screen.queryByText(button)).toBeNull();
	},
);

it.each([
	["waiting", "The handover starts when the agent finishes its current work."],
	["writing", "Writing a handover…"],
	[
		"starting",
		"The new conversation is starting. If it asks a question in its terminal, answer it there.",
	],
	[
		"failed",
		"The handover couldn't be written: no answer. This conversation is unchanged.",
	],
] as const)("restores %s after reopening", async (state, words) => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		handover: { state, reason: "empty", episode: "handover" },
	});
	render(
		<ChatComposer
			session={chatComposerSessionFixture("claude")}
			disabled={false}
		/>,
	);
	expect(await screen.findByText(words)).toBeTruthy();
});

it("an unconfirmed handover shows its own failure without sending compact", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({ ...facts, canHandover: true });
	vi.mocked(reduceAgentContext).mockRejectedValue(new Error("not admitted"));
	render(
		<ChatComposer
			session={chatComposerSessionFixture("claude")}
			disabled={false}
		/>,
	);
	fireEvent.click(await screen.findByText("Start fresh with a handover"));
	fireEvent.click(screen.getByText("Start fresh"));
	expect(
		await screen.findByText(
			"The handover couldn't be written: the request could not be confirmed. This conversation is unchanged.",
		),
	).toBeTruthy();
	expect(screen.queryByText(button)).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	expect(screen.getByText(button)).toBeTruthy();
	expect(screen.getByText("Start fresh with a handover")).toBeTruthy();
	expect(readAgentLoad).toHaveBeenCalledTimes(1);
});

it.each([0, 30])(
	"keeps the whole terminal total when %i inputs have headers",
	async (named) => {
		vi.mocked(readAgentLoad).mockResolvedValue({
			...facts,
			line: "messages",
			messageCount: 46,
			senders: named ? [{ kind: "agent", name: "planner", count: named }] : [],
		});
		render(
			<>
				<NativeAgentLoad
					profile="local"
					agent={managedAgentFixture({ provider: "codex" })}
					runtime={{
						activity: "working",
						lifecycle: "running",
						attention: "none",
						terminalEpoch: "one",
						revision: "1",
						observedThroughOutputSeq: "1",
						source: "provider_event",
					}}
				/>
				<AgentLoadFacts profile="local" agentId="agent-1" />
			</>,
		);
		const line = await screen.findByText("This agent got 46 messages in the last 3 hours.");
		const unnamed = await screen.findByText("No sender named");
		expect(unnamed.nextElementSibling?.textContent).toBe(String(46 - named));
		if (named) {
			expect(screen.getByText("planner").nextElementSibling?.textContent).toBe("30");
			focusByKeyboard(line);
			expect((await screen.findByRole("tooltip")).textContent).toBe(
				"30 from planner and 16 with no sender named.",
			);
		} else expect(line.tabIndex).toBe(-1);
	},
);

it("keeps a terminal handover failure visible when the agent ends", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		handover: { state: "failed", reason: "changed" },
	});
	render(
		<NativeAgentLoad
			profile="local"
			agent={managedAgentFixture({ provider: "claude" })}
			runtime={{
				activity: "waiting",
				lifecycle: "exited",
				attention: "none",
				terminalEpoch: "before",
				revision: "1",
				observedThroughOutputSeq: "1",
				source: "provider_event",
			}}
		/>,
	);
	expect(
		await screen.findByText(
			"The handover couldn't be written: the agent changed or ended. This conversation is unchanged.",
		),
	).toBeTruthy();
	expect(screen.queryByText(button)).toBeNull();
	expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
});

function showHandover() {
	render(
		<ChatComposer
			session={chatComposerSessionFixture("claude")}
			disabled={false}
		/>,
	);
}

it.each(["waiting", "failed", "uncertain"] as const)(
	"dismisses the kept %s request by its own episode",
	async (state) => {
		vi.mocked(readAgentLoad)
			.mockResolvedValueOnce({
				...facts,
				handover: { state, reason: "interleaved", episode: "handover" },
			})
			.mockResolvedValue(facts);
		showHandover();
		if (state === "failed")
			await screen.findByText(/another message came in between/);
		fireEvent.click(
			await screen.findByRole("button", {
				name: state === "waiting" ? "Cancel handover" : "Hide",
			}),
		);
		await screen.findByText(button);
		expect(readAgentLoad).toHaveBeenLastCalledWith(
			"local",
			"agent-1",
			"handover",
		);
	},
);

it("tries a kept failure again without asking twice, and hides it after a refusal", async () => {
	const kept = {
		...facts,
		handover: { state: "failed", reason: "interleaved", episode: "handover" },
	} as const;
	vi.mocked(readAgentLoad).mockResolvedValue(kept);
	vi.mocked(reduceAgentContext)
		.mockRejectedValueOnce(new Error("offline"))
		.mockResolvedValue({ state: "writing" });
	showHandover();
	fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
	await screen.findByText(/the request could not be confirmed/);
	fireEvent.click(screen.getByRole("button", { name: "Hide" }));
	expect(readAgentLoad).toHaveBeenLastCalledWith(
		"local",
		"agent-1",
		"handover",
	);
	fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
	await screen.findByText("Writing a handover…");
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(reduceAgentContext).toHaveBeenCalledTimes(2);
	expect(reduceAgentContext).toHaveBeenLastCalledWith("agent-1");
});

it("does not cancel the new handover on the second click of Try again", async () => {
	const episode = "handover";
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		handover: { state: "failed", reason: "interleaved", episode: "old" },
	});
	vi.mocked(reduceAgentContext).mockResolvedValue({
		state: "waiting",
		episode,
	});
	showHandover();
	const clock = vi.spyOn(performance, "now").mockReturnValue(100);
	fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
	const cancel = await screen.findByRole("button", { name: "Cancel handover" });
	clock.mockReturnValue(220);
	fireEvent.click(cancel, { detail: 1 });
	expect(readAgentLoad).toHaveBeenCalledTimes(1);
	clock.mockReturnValue(601);
	fireEvent.click(cancel, { detail: 1 });
	expect(readAgentLoad).toHaveBeenLastCalledWith("local", "agent-1", episode);
});

it("keeps both actions and explains a failed resend", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		handover: { state: "uncertain", episode: "handover" },
	});
	vi.mocked(reduceAgentContext).mockRejectedValue(new Error("offline"));
	showHandover();
	fireEvent.click(await screen.findByText("Send it again"));
	await screen.findByText(
		"The handover couldn't be sent. Try again when the agent is running.",
	);
	expect(
		screen
			.getByRole("button", { name: "Send it again" })
			.hasAttribute("disabled"),
	).toBe(false);
	expect(
		screen.getByRole("button", { name: "Hide" }).hasAttribute("disabled"),
	).toBe(false);
});

it("does not dismiss the returned actions on the second click of a double-click", async () => {
	vi.mocked(readAgentLoad)
		.mockResolvedValueOnce({
			...facts,
			handover: { state: "uncertain", episode: "handover" },
		})
		.mockResolvedValue({ ...facts, canHandover: true, episode: "long" });
	showHandover();
	const clock = vi.spyOn(performance, "now").mockReturnValue(100);
	fireEvent.click(await screen.findByRole("button", { name: "Hide" }), {
		detail: 1,
	});
	// The replacement line can arrive after a slow backend round trip.
	clock.mockReturnValue(800);
	await screen.findByText(button);
	const hide = screen.getByRole("button", { name: "Hide" });
	fireEvent.click(hide, { detail: 2 });
	fireEvent.click(hide, { detail: 1 });
	expect(readAgentLoad).toHaveBeenCalledTimes(2);
	expect(screen.getByText("Start fresh with a handover")).toBeTruthy();
	clock.mockReturnValue(1301);
	fireEvent.click(hide, { detail: 1 });
	expect(readAgentLoad).toHaveBeenLastCalledWith("local", "agent-1", "long");
});

it("explains why an oversized handover stopped before the switch", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		handover: { state: "failed", reason: "too_long" },
	});
	showHandover();
	await screen.findByText(
		"The handover couldn't be written: the handover is too long. This conversation is unchanged.",
	);
});

it("queues a retained answer only on request", async () => {
	vi.mocked(readAgentLoad)
		.mockResolvedValueOnce({
			...facts,
			handover: { state: "uncertain", episode: "handover" },
		})
		.mockResolvedValue(facts);
	vi.mocked(reduceAgentContext).mockResolvedValue({ state: "queued" });
	showHandover();
	await screen.findByText(
		"The new conversation started, but its handover may not have arrived.",
	);
	expect(reduceAgentContext).not.toHaveBeenCalled();
	fireEvent.click(screen.getByText("Send it again"));
	await screen.findByText(button);
	expect(reduceAgentContext).toHaveBeenCalledExactlyOnceWith(
		"agent-1",
		undefined,
		"handover",
	);
});

it("says when compacting is already under way", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({ ...facts, canHandover: true });
	vi.mocked(reduceAgentContext).mockRejectedValue(
		new DureBackendRequestError("agent_context_busy", "busy", {
			kind: "operation",
			disposition: "terminal",
		}),
	);
	showHandover();
	fireEvent.click(await screen.findByText("Start fresh with a handover"));
	fireEvent.click(screen.getByText("Start fresh"));
	await screen.findByText("This agent is already compacting its conversation.");
});

it("forgets an open question when a handover starts elsewhere", async () => {
	const offer = { ...facts, canHandover: true };
	vi.mocked(readAgentLoad).mockResolvedValue(offer);
	showHandover();
	fireEvent.click(await screen.findByText("Start fresh with a handover"));
	expect(screen.getByRole("dialog")).toBeTruthy();
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		handover: { state: "writing" },
	});
	act(() => refreshAgentLoad("local", undefined));
	await screen.findByText("Writing a handover…");
	vi.mocked(readAgentLoad).mockResolvedValue(offer);
	act(() => refreshAgentLoad("local", undefined));
	await screen.findByText(button);
	expect(screen.queryByRole("dialog")).toBeNull();
});

const quiet = { ...facts, line: undefined, episode: undefined };
const unconfirmed = {
	count: 1,
	episode: "message-1",
	state: "uncertain" as const,
	text: "Run the tests\non Windows too.",
};

it.each([
	[1, "1 message is waiting for this agent."],
	[3, "3 messages are waiting for this agent."],
] as const)(
	"counts %i waiting after the handover arrived, beside the usual line",
	async (waiting, words) => {
		vi.mocked(readAgentLoad).mockResolvedValue({
			...facts,
			messages: { waiting },
		});
		showHandover();
		expect(await screen.findByText(words)).toBeTruthy();
		expect(screen.getByText(button)).toBeTruthy();
	},
);

it("adds the count to the handover's own line", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...quiet,
		handover: { state: "writing", episode: "handover" },
		messages: { waiting: 2 },
	});
	showHandover();
	const line = await screen.findByText(
		"Writing a handover… 2 messages are waiting for this agent.",
	);
	expect(line.getAttribute("role")).toBe("status");
	expect(screen.getAllByText(/2 messages are waiting/)).toHaveLength(1);
});

it.each([
	[
		"uncertain",
		"A message may not have arrived. If the agent didn't answer it, send it again.",
		"Send it again",
	],
	[
		"other_conversation",
		"A message for the earlier conversation wasn't sent.",
		"Send",
	],
] as const)(
	"shows the whole %s message and sends it only on request",
	async (state, words, action) => {
		vi.mocked(readAgentLoad)
			.mockResolvedValueOnce({
				...quiet,
				messages: { unconfirmed: { ...unconfirmed, state } },
			})
			.mockResolvedValue(quiet);
		vi.mocked(reduceAgentContext).mockResolvedValue({ state: "queued" });
		showHandover();
		expect((await screen.findByRole("status")).textContent).toBe(words);
		const text = screen.getByText(/Run the tests/);
		expect(text.textContent).toBe(unconfirmed.text);
		expect(text.tabIndex).toBe(0);
		expect(reduceAgentContext).not.toHaveBeenCalled();
		fireEvent.click(screen.getByText(action));
		await waitFor(() => expect(screen.queryByText(words)).toBeNull());
		expect(reduceAgentContext).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			undefined,
			"message-1",
		);
	},
);

it("dismisses one message by its own ID and guards the next from the same click", async () => {
	const second = { ...unconfirmed, episode: "message-2", text: "And Linux." };
	vi.mocked(readAgentLoad)
		.mockResolvedValueOnce({
			...quiet,
			messages: { unconfirmed: { ...unconfirmed, count: 2 } },
		})
		.mockResolvedValue({ ...quiet, messages: { unconfirmed: second } });
	showHandover();
	const clock = vi.spyOn(performance, "now").mockReturnValue(100);
	expect((await screen.findByRole("status")).textContent).toBe(
		"A message may not have arrived. If the agent didn't answer it, send it again. This is the first of 2.",
	);
	fireEvent.click(screen.getByRole("button", { name: "Don't send" }));
	await screen.findByText("And Linux.");
	expect(readAgentLoad).toHaveBeenLastCalledWith(
		"local",
		"agent-1",
		"message-1",
	);
	fireEvent.click(screen.getByRole("button", { name: "Don't send" }), {
		detail: 1,
	});
	fireEvent.click(screen.getByText("Send it again"), { detail: 1 });
	expect(readAgentLoad).toHaveBeenCalledTimes(2);
	expect(reduceAgentContext).not.toHaveBeenCalled();
	clock.mockReturnValue(700);
	fireEvent.click(screen.getByRole("button", { name: "Don't send" }), {
		detail: 1,
	});
	expect(readAgentLoad).toHaveBeenLastCalledWith(
		"local",
		"agent-1",
		"message-2",
	);
});

it("explains a failed resend, and says instead when the conversation is another one", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...quiet,
		messages: { unconfirmed },
	});
	vi.mocked(reduceAgentContext).mockRejectedValue(new Error("offline"));
	showHandover();
	fireEvent.click(await screen.findByText("Send it again"));
	await screen.findByText(
		"The message couldn't be sent. Try again when the agent is running.",
	);
	const again = screen.getByRole("button", { name: "Send it again" });
	expect(again.hasAttribute("disabled")).toBe(false);
	vi.mocked(readAgentLoad).mockResolvedValue({
		...quiet,
		messages: { unconfirmed: { ...unconfirmed, state: "other_conversation" } },
	});
	fireEvent.click(again);
	await screen.findByText(
		"A message for the earlier conversation wasn't sent.",
	);
});

it("shows a message on another backend, which takes no request to send it again", async () => {
	vi.mocked(readAgentLoad).mockResolvedValue({
		...quiet,
		messages: { unconfirmed },
	});
	render(
		<NativeAgentLoad
			profile="remote"
			agent={managedAgentFixture({ provider: "claude" })}
			runtime={{
				activity: "waiting",
				lifecycle: "running",
				attention: "none",
				terminalEpoch: "one",
				revision: "1",
				observedThroughOutputSeq: "1",
				source: "provider_event",
			}}
		/>,
	);
	await screen.findByText(
		"A message may not have arrived. If the agent didn't answer it, send it again. To send it, copy it into the message box.",
	);
	expect(screen.getByText(/Run the tests/)).toBeTruthy();
	expect(screen.queryByText("Send it again")).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: "Don't send" }));
	expect(vi.mocked(readAgentLoad).mock.lastCall?.slice(0, 3)).toEqual([
		"remote",
		expect.any(String),
		"message-1",
	]);
});


vi.mock("@/lib/work/openWorkRow", () => ({ openWorkRow: vi.fn() }));

it("clamps a long hand-off to three lines without a tooltip and keeps the recipient pressable", async () => {
	const work = `Check {name} & ${"one long instruction ".repeat(30).trimEnd()}`;
	vi.mocked(readAgentLoad).mockResolvedValue({
		...facts,
		line: undefined,
		handOff: { agentId: "child", name: "Test team", work },
	});
	render(<AgentLoadLine agentId="parent" profile="build" busy={false} />);
	const target = await screen.findByRole("button", { name: "Test team" });
	const row = target.closest('[data-slot="agent-hand-off"]');
	expect(row?.textContent).toBe(
		`Handed to Test team: ${work}`,
	);
	expect(row?.querySelector(".line-clamp-3")?.textContent).toContain(work);
	expect(target.closest("[title]")).toBeNull();
	expect(row?.querySelector("[title]")).toBeNull();
	fireEvent.mouseEnter(target);
	expect(screen.queryByRole("tooltip")).toBeNull();
	fireEvent.click(target);
	expect(openWorkRow).toHaveBeenCalledWith({ key: "build\nchild" });
});

it.each([[1, "1 worker"], [3, "3 workers"]] as const)("names %i workers beside the recipient", async (workers, words) => {
  vi.mocked(readAgentLoad).mockResolvedValue({
    ...facts, line: undefined, handOff: { agentId: "child", name: "Sam", work: "Review the tests", workers },
  });
  render(<AgentLoadLine agentId="parent" profile="build" busy={false} />);
  const target = await screen.findByRole("button", { name: "Sam" });
  expect(target.closest('[data-slot="agent-hand-off"]')?.textContent).toBe(
    `Handed to Sam with ${words}: Review the tests`,
  );
});
