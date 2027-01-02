// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { goesOnElsewhereText } from "@/components/team/AgentContinuesLine";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useAgentUnfinished } from "@/lib/agents/agentUnfinishedStore";
import { currentLang, t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { momentLabel } from "@/lib/ui/moment";
import type { AgentNow } from "@/lib/work/agentNow";
import type { WriteFirstOutcome } from "@/lib/work/writeFirst";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({
	list: { subscribe: () => () => {}, getState: () => mocks.state },
	state: { sources: [] as { profile: string; state: string; server: string }[] },
	writeFirst: vi.fn<(...args: unknown[]) => Promise<WriteFirstOutcome>>(),
}));
vi.mock("@/lib/work/writeFirst", () => ({ writeFirst: mocks.writeFirst }));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({ directConversations: () => mocks.list }));

import { WorkWriteFirst } from "@/components/work/WorkWriteFirst";

const placeholder = () => t("team.composer.placeholder", { name: "Atlas" });

const box = () => screen.getByPlaceholderText(placeholder()) as HTMLTextAreaElement;

const show = () => render(<WorkWriteFirst profile="server-1" agentId="agent-agy" name="Atlas" />);

async function write(words: string) {
	show();
	fireEvent.change(box(), { target: { value: words } });
	await act(async () => {
		fireEvent.submit(box().closest("form") as HTMLFormElement);
	});
	return box();
}

afterEach(() => {
	cleanup();
	mocks.writeFirst.mockReset();
	mocks.state = { sources: [] };
	useBackendCompatibilityStore.setState({ backends: [] });
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
	useAgentUnfinished.setState({ items: {}, dismissing: {}, dismissError: {} });
	useAgentAttention.setState({ displayStates: {}, restingAfterFailure: {}, recoveryResumesOn: {} });
	useStore.setState({ agents: [] });
});

describe("the box of an agent that has not written to the person (#3111)", () => {
	it("only calls the first conversation empty while its computer can be reached", () => {
		const server = "studio";
		const profile = "server-1";
		const view = show();
		const empty = () => screen.queryByText(t("work.conversation.nothingYet"));
		const source = (state: string) => {
			mocks.state = { sources: [{ profile, server, state }] };
			view.rerender(<WorkWriteFirst profile={profile} agentId="agent-agy" name="Atlas" />);
		};
		fireEvent.change(box(), { target: { value: "Hello" } });
		source("unreachable");
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.unreachable", { server }));
		expect(empty()).toBeNull();
		source("ready");
		expect(empty()).toBeTruthy();
		act(() => useBackendCompatibilityStore.setState({ backends: [{ profileId: profile, remote: null, kind: "unreachable" }] }));
		expect(empty()).toBeNull();
		source("unreachable");
		act(() => useBackendCompatibilityStore.setState({ backends: [] }));
		expect(empty()).toBeNull();
		source("ready");
		expect(empty()).toBeTruthy();
		expect(box().value).toBe("Hello");
	});

	it("says over the box when the agent continues by itself, and when it stopped (#4550)", () => {
		const at = Date.now();
		const box = (now: AgentNow) => <WorkWriteFirst profile="server-1" agentId="agent-agy" name="Atlas" now={now} />;
		const view = render(box({ kind: "continues", atMs: at }));
		const line = () => document.querySelector("[data-slot=team-agent-now]")?.textContent;
		expect(line()).toBe(t("agents.row.continuesAt", { time: clockTimeLabel(at, currentLang()) }));
		view.rerender(box({ kind: "waits", display: "error", stop: { sinceMs: at } }));
		expect(line()).toBe(`${t("agents.chat.lifecycle.turn_failed")}${momentLabel(at, at)}`);
	});

	it("names the provider an agent at both limits goes on with (#2857)", () => {
		const at = Date.now() + 3_600_000;
		useStore.setState({ agents: [agentFixture({ id: "agent-agy", provider: "claude" })] });
		useAgentAttention.setState({ recoveryResumesOn: { "agent-agy": "codex" } });
		render(<WorkWriteFirst profile="local" agentId="agent-agy" name="Atlas" now={{ kind: "continues", atMs: at }} />);
		expect(document.querySelector("[data-slot=team-agent-now]")?.textContent).toBe(
			goesOnElsewhereText({ from: "claude", to: "codex" }, at),
		);
	});

	it("drops the server wait when it answers and keeps the first draft", () => {
		const server = "Build";
		mocks.state = { sources: [{ profile: "server-1", state: "busy", server }] };
		const view = show();
		fireEvent.change(box(), { target: { value: "Hello" } });
		expect(screen.getByRole("status").textContent).toBe(t("work.conversation.busyServer", { server }));
		mocks.state = { sources: [{ profile: "server-1", state: "ready", server }] };
		view.rerender(<WorkWriteFirst profile="server-1" agentId="agent-agy" name="Atlas" />);
		expect(screen.queryByRole("status")).toBeNull();
		expect(box().value).toBe("Hello");
	});

	it("is there before anything was said, and its first send writes to that agent on its backend", async () => {
		mocks.writeFirst.mockResolvedValue({ taken: true });
		expect(await write("Hello")).toHaveProperty("value", "");
		expect(screen.getByText(t("work.conversation.nothingYet"))).toBeTruthy();
		expect(mocks.writeFirst).toHaveBeenCalledExactlyOnceWith(
			mocks.list, { profile: "server-1", agentId: "agent-agy" }, "Hello", expect.any(String), [],
		);
	});

	it("sends a pasted image as the first message with no words", async () => {
		mocks.writeFirst.mockResolvedValue({ taken: true });
		show();
		const file = new File(["png"], "picture.png", { type: "image/png" });
		fireEvent.paste(box(), {
			clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" },
		});
		expect(await screen.findByText("picture.png")).toBeTruthy();
		await act(async () => {
			fireEvent.keyDown(box(), { key: "Enter" });
		});
		expect(mocks.writeFirst).toHaveBeenCalledExactlyOnceWith(
			mocks.list, { profile: "server-1", agentId: "agent-agy" }, "", expect.any(String),
			[expect.objectContaining({ fileName: "picture.png", mediaType: "image/png", bytes: 3, dataB64: "cG5n" })],
		);
		expect(screen.queryByText("picture.png")).toBeNull();
	});

	it("gives a message the cloud was not given back with one button, which sends it once as a new message", async () => {
		const text = "Write to kim@example.com";
		mocks.writeFirst.mockResolvedValueOnce({ taken: false, notice: { reason: "cloud_task_private" } });
		expect(await write(text)).toHaveProperty("value", text);
		expect(screen.getByText(t("work.cloud.messagePrivate"))).toBeTruthy();
		expect(screen.queryByText(t("team.notice.notSent"))).toBeNull();

		mocks.writeFirst.mockResolvedValueOnce({ taken: true });
		const button = screen.getByRole("button", { name: t("work.cloud.sendAnyway") });
		await act(async () => { button.click(); button.click(); });
		expect(mocks.writeFirst).toHaveBeenCalledTimes(2);
		const [refused, again] = mocks.writeFirst.mock.calls;
		expect(again[2]).toBe(refused[2]);
		expect(again[3]).not.toBe(refused[3]);
		expect(box().value).toBe("");
		expect(screen.queryByText(t("work.cloud.messagePrivate"))).toBeNull();
		expect(document.activeElement).toBe(box());
	});

	it("says no more of a private detail once the words are changed, and still says it after another conversation", async () => {
		mocks.writeFirst.mockResolvedValueOnce({ taken: false, notice: { reason: "cloud_task_private" } });
		await write("Write to kim@example.com");
		cleanup();
		show();
		expect(screen.getByText(t("work.cloud.messagePrivate"))).toBeTruthy();
		fireEvent.change(box(), { target: { value: "Write to them" } });
		expect(screen.queryByText(t("work.cloud.messagePrivate"))).toBeNull();
		expect(screen.queryByRole("button", { name: t("work.cloud.sendAnyway") })).toBeNull();
	});

	it("keeps the words and says what to do when the backend opens nothing", async () => {
		mocks.writeFirst.mockResolvedValue({ taken: false, notice: { reason: "hosting.server_update" } });
		expect(await write("Hello")).toHaveProperty("value", "Hello");
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.serverUpdate"));
	});

	it("keeps the words and why when the opened conversation refused them: it is not listed before a message is in it", async () => {
		mocks.writeFirst.mockResolvedValue({ taken: false, notice: { reason: "frozen" } });
		expect(await write("Hello")).toHaveProperty("value", "Hello");
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.frozen"));
	});

	it("lets a post the device keeps go from the box, and says it is sent again", async () => {
		mocks.writeFirst.mockResolvedValue({ taken: false, notice: { reason: "not_sent" } });
		expect(await write("Hello")).toHaveProperty("value", "");
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.notSent"));
	});

	it("keeps what is written while another row shows", () => {
		show();
		fireEvent.change(box(), { target: { value: "Half a thought" } });
		cleanup();
		show();
		expect(box()).toHaveProperty("value", "Half a thought");
	});

	it("ignores a namesake agent from another backend profile for unfinished notices", () => {
		const localSameId = managedAgentFixture({ id: "agent-agy", name: "Local Atlas" });
		useStore.setState({ agents: [localSameId] });
		useAgentAttention.setState({ displayStates: { "agent-agy": "working" } });
		useAgentUnfinished.getState().applyBatch(
			"local",
			["agent-agy"],
			new Map([
				[
					"agent-agy",
					{
						agentId: "agent-agy",
						episode: "rest:term:local-1:0",
						trigger: "stopped",
						worktree: { uncommittedFiles: 3, unpushedCommits: 0 },
						observedAtMs: 1_700_000_000_000,
					},
				],
			]),
		);
		useAgentUnfinished.getState().applyBatch(
			"server-1",
			["agent-agy"],
			new Map([
				[
					"agent-agy",
					{
						agentId: "agent-agy",
						episode: "rest:term:remote-1:0",
						trigger: "ended",
						cause: "no_completed_turn",
						observedAtMs: 1_700_000_000_000,
					},
				],
			]),
		);

		show();
		// Renders server-1's unfinished bar (not suppressed by local namesake's
		// "working" displayState and not showing local's "3 changed files").
		const status = screen.getByRole("status");
		expect(status.textContent).toContain(t("work.unfinished.ended"));
		expect(status.textContent).toContain(t("work.unfinished.noCompletedTurn"));
		expect(status.textContent).not.toContain(
			t("work.unfinished.uncommittedOther", { count: 3 }),
		);
	});
});
