// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkConversationSource, WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { t } from "@/lib/i18n";
import type { WorkspaceStatus } from "@/lib/ipc/backendWorkspace";
import type { PersonalCalls } from "@/lib/team/client/personalTeamClient";
import type { FileCalls } from "@/lib/team/client/workspaceFiles";
import { createDirectConversations, type DirectConversations } from "@/lib/team/direct/directConversations";
import { READ_DEADLINE_MS } from "@/lib/work/conversationWait";

const held = vi.hoisted(() => ({ list: undefined as unknown }));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({ directConversations: () => held.list }));
vi.mock("@/components/work/WorkDetail", () => ({ WorkDetailColumn: () => null }));
// Every row, as a window tall enough for them shows them.
vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({ items }: { items: { key: string; content: ReactNode }[] }) => (
		<ol>
			{items.map((item) => (
				<li key={item.key}>{item.content}</li>
			))}
		</ol>
	),
}));

const UNREACHED = { code: "team_unreachable" };
const NOT_ALLOWED = { code: "team_not_allowed" };
const OPEN: WorkspaceStatus = { says: "open", workspace: { organization: "org-server", person: "prn-me" }, files: false };
/** One whose messages can say which question they answer. */
const ASKS: WorkspaceStatus = {
	says: "open",
	workspace: { organization: "org-server", person: "prn-me" },
	files: false,
	answers: true,
};

const said = (seq: number, author: string, body: string) => ({
	id: `m-${seq}`,
	conversation: "cnv-docs",
	seq,
	author,
	body,
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: 1_797_760_000_000 + seq,
	replies: 0,
});

/** A server's workspace as `hub_personal` lets a window ask it: the person's
 * conversations with its agents and the messages of one. Whatever else a
 * window asks never leaves the app. */
function server() {
	const there = {
		down: false,
		/** The messages are not answered. */
		silent: false,
		asked: [] as string[],
		/** The conversation's messages. */
		messages: [said(1, "prn-docs", "Deployed the install page.")] as Record<string, unknown>[],
		/** What the person sent it. */
		commands: [] as unknown[],
		/** The backends whose connection was asked for. */
		profiles: [] as string[],
		status: vi.fn(async (): Promise<WorkspaceStatus> => (there.down ? { says: "unreachable" } : OPEN)),
		calls: undefined as unknown as PersonalCalls & FileCalls,
		/** The connection ends: the watch it held ends with it. */
		away() {
			there.down = true;
			for (const end of watches.splice(0)) end(UNREACHED);
		},
	};
	const watches: ((error: unknown) => void)[] = [];
	there.calls = {
		query: async (query) => {
			const { read } = query as { read: string };
			there.asked.push(read);
			if (there.down) throw UNREACHED;
			if (read === "recent")
				return {
					answer: {
						answer: "recent",
						with: {
							items: [
								{
									conversation: "cnv-docs",
									kind: "dm",
									with: [{ principal: "prn-docs", kind: "agent", agentId: "agent-docs", name: "docs-site" }],
									newest: { seq: 1, atMs: 1_797_760_000_001, author: "prn-docs", text: "Deployed.", files: 0 },
									unread: 1,
									lastReadSeq: 0,
								},
							],
						},
					},
				};
			if (read === "timeline") {
				if (there.silent) return new Promise(() => {});
				return {
					answer: { answer: "messages", with: { messages: there.messages, more: false } },
				};
			}
			throw NOT_ALLOWED;
		},
		command: async (command) => {
			there.commands.push(command);
			return { reply: { reply: "done" } };
		},
		upload: async () => ({ upload: "0f1e" }),
		file: async () => ({ refused: { refused: "denied" } }),
		watch: (from) => {
			if (there.down) return Promise.reject(UNREACHED);
			return from === undefined
				? Promise.resolve({ answer: { answer: "watched", with: { gap: true, events: [], cursor: "k1" } } })
				: new Promise((_resolve, reject) => watches.push(reject));
		},
	};
	return there;
}

function listOf(there: ReturnType<typeof server>): DirectConversations {
	const list = createDirectConversations({
		status: () => there.status(),
		calls: (profile) => {
			there.profiles.push(profile);
			return there.calls;
		},
		openWith: async () => ({ refused: { reason: "unsupported" } }),
		kept: () => ({ list: () => [], put: () => {}, drop: () => {}, onChange: () => () => {}, alone: (work) => work() }),
		onKept: () => () => {},
		personName: "You",
		shown: () => {},
		visibility: { visible: () => true, onChange: () => () => {} },
	});
	held.list = list;
	list.setSources([{ profile: "server-1", server: "Build server" }]);
	return list;
}

/** The row of the list as the Work screen picks it: an agent this app does
 * not run. */
const rowOf = (list: DirectConversations): WorkRow => {
	const direct = list.getState().rows[0];
	return { key: `server-1\n${direct.conversation}`, waits: true, direct };
};

const show = (row: WorkRow) =>
	render(
		<TooltipProvider>
			<WorkConversationSource profile="server-1">
				<WorkDirectConversation row={row} />
			</WorkConversationSource>
		</TooltipProvider>,
	);

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const reading = () => screen.queryByText(t("work.conversation.reading"));
const again = () => screen.getByRole("button", { name: t("common.retry") });
const box = () => screen.queryByPlaceholderText(t("team.composer.placeholder", { name: "docs-site" }));
/** What the conversation's messages say. */
const messages = () => [...document.querySelectorAll('[data-slot="team-message"]')].map((each) => each.textContent ?? "");
const unreachable = t("work.conversation.unreachable", { server: "Build server" });

/** A question of the server's agent, as its backend keeps it (#2825). */
const asked = (ask: Record<string, unknown>) => ({ ...said(2, "prn-docs", "May I publish the docs?"), ask });
const publishOrNot = {
	kind: "select",
	minSelections: 1,
	maxSelections: 1,
	options: [
		{ id: "publish", label: "Publish" },
		{ id: "wait", label: "Not now" },
	],
};

/** The conversation of a server whose agent asked `ask`, open. */
async function showAsked(ask: Record<string, unknown>) {
	const there = server();
	there.status.mockImplementation(async () => ASKS);
	there.messages.push(asked(ask));
	const list = listOf(there);
	const stop = list.watch();
	await pass(2_000);
	show(rowOf(list));
	await pass(2_000);
	return { there, stop };
}

beforeEach(() => {
	vi.useFakeTimers();
	vi.stubGlobal(
		"IntersectionObserver",
		class {
			observe() {}
			unobserve() {}
			disconnect() {}
			takeRecords() {
				return [];
			}
		},
	);
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

describe("a server agent's question (#2825)", () => {
	it("is answered on its card toward that server alone, for that conversation and question, and nothing is kept here", async () => {
		const { there, stop } = await showAsked({ response: publishOrNot, state: "open" });
		fireEvent.click(screen.getByRole("button", { name: "Publish" }));
		await pass(1_000);
		expect(there.commands).toEqual([
			expect.objectContaining({
				do: "post",
				conversation: "cnv-docs",
				answers: { seq: 2, value: { kind: "select", optionIds: ["publish"] } },
			}),
		]);
		// Through that server's connection, and no other backend's.
		expect(new Set(there.profiles)).toEqual(new Set(["server-1"]));
		// No decision of this computer's comes of it.
		expect(screen.queryByRole("button", { name: t("team.decisions.keep") })).toBeNull();
		stop();
	});

	it("shows its fields as plain boxes, never masked as a secret is", async () => {
		const { stop } = await showAsked({
			response: { kind: "fields", fields: [{ id: "branch", label: "Branch" }] },
			state: "open",
		});
		const box = screen.getByLabelText("Branch") as HTMLInputElement;
		expect(box.type).toBe("text");
		expect(document.querySelector('input[type="password"]')).toBeNull();
		fireEvent.change(box, { target: { value: "release" } });
		expect(box.value).toBe("release");
		stop();
	});

	it("names the server on a card that asks leave, its name whole", async () => {
		const { stop } = await showAsked({ response: publishOrNot, permission: true, state: "open" });
		const line = t("team.question.permissionOn", { server: "Build server" });
		const card = document.querySelector('[data-slot="team-ask"]');
		const shown = [...(card?.querySelectorAll("p") ?? [])].find((each) => each.textContent === line);
		expect(shown).toBeDefined();
		const words = [...(shown?.querySelectorAll(".whitespace-nowrap") ?? [])].map((word) => word.textContent);
		expect(words).toEqual(["Build", "server"]);
		stop();
	});

	it("names no server on a card that asks nothing of the kind", async () => {
		const { stop } = await showAsked({ response: publishOrNot, state: "open" });
		const card = document.querySelector('[data-slot="team-ask"]');
		expect(card?.textContent).not.toContain("Build server");
		stop();
	});
});

describe("a conversation with an agent on a server", () => {
	it("opens: its messages show, and the person can answer", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(2_000);
		expect(messages()).toHaveLength(1);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(reading()).toBeNull();
		expect(screen.getByPlaceholderText(t("team.composer.placeholder", { name: "docs-site" }))).toBeTruthy();
		// Only what a server is asked was asked of it.
		expect(new Set(there.asked)).toEqual(new Set(["recent", "timeline"]));
		stop();
	});

	it("says that the server can't be reached, by the person's name for it, and reads when it is back", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		const row = rowOf(list);
		// The server goes away before its conversation was opened.
		there.away();
		await pass(1_000);
		show(row);
		await pass(1_000);
		expect(reading()).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(unreachable);
		// Still away: asked again at once, and said again.
		const asked = there.status.mock.calls.length;
		fireEvent.click(again());
		await pass(100);
		expect(there.status.mock.calls.length).toBe(asked + 1);
		expect(screen.getByRole("status").textContent).toContain(unreachable);
		// Back: the same button reads it.
		there.down = false;
		fireEvent.click(again());
		await pass(3_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(screen.queryByText(unreachable)).toBeNull();
		stop();
	});

	it("keeps what was read when the server goes away, and says so with the way to try again", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(2_000);
		expect(messages()).toHaveLength(1);
		there.away();
		await pass(1_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(screen.getByRole("status").textContent).toContain(unreachable);
		// Back, and tried again: nothing is said of it any more.
		there.down = false;
		fireEvent.click(again());
		await pass(3_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(screen.queryByText(unreachable)).toBeNull();
		stop();
	});

	it("never stays at Reading: one that is not read in time says so, with the way to try again", async () => {
		const there = server();
		there.silent = true;
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(READ_DEADLINE_MS - 3_000);
		expect(reading()).not.toBeNull();
		// No box in any wait: there is nothing to answer yet.
		expect(box()).toBeNull();
		await pass(3_000);
		expect(reading()).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.notRead"));
		expect(box()).toBeNull();
		// Tried again, it is read from the start.
		there.silent = false;
		fireEvent.click(again());
		await pass(2_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(box()).not.toBeNull();
		stop();
	});
});
