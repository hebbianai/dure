// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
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

const UNREACHED = { code: "team_unreachable" };
const NOT_ALLOWED = { code: "team_not_allowed" };
const OPEN: WorkspaceStatus = { says: "open", workspace: { organization: "org-server", person: "prn-me" }, files: false };

const said = (seq: number, author: string, body: string) => ({
	id: `m-${seq}`,
	conversation: "cnv-web",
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
		status: vi.fn(async (): Promise<WorkspaceStatus> => (there.down ? { says: "unreachable" } : OPEN)),
		calls: undefined as unknown as PersonalCalls & FileCalls,
	};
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
									conversation: "cnv-web",
									kind: "dm",
									with: [{ principal: "prn-web", kind: "agent", agentId: "agent-web", name: "web-lead" }],
									newest: { seq: 1, atMs: 1_797_760_000_001, author: "prn-web", text: "Deployed.", files: 0 },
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
					answer: { answer: "messages", with: { messages: [said(1, "prn-web", "Deployed the orders page.")], more: false } },
				};
			}
			throw NOT_ALLOWED;
		},
		command: async () => ({ reply: { reply: "done" } }),
		upload: async () => ({ upload: "0f1e" }),
		file: async () => ({ refused: { refused: "denied" } }),
		watch: (from) => {
			if (there.down) return Promise.reject(UNREACHED);
			return from === undefined
				? Promise.resolve({ answer: { answer: "watched", with: { gap: true, events: [], cursor: "k1" } } })
				: new Promise(() => {});
		},
	};
	return there;
}

function listOf(there: ReturnType<typeof server>): DirectConversations {
	const list = createDirectConversations({
		status: () => there.status(),
		calls: () => there.calls,
		openWith: async () => ({ refused: { reason: "unsupported" } }),
		kept: () => ({ list: () => [], put: () => {}, drop: () => {}, onChange: () => () => {} }),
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

describe("a conversation with an agent on a server", () => {
	it("opens: its messages show, and the person can answer", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(2_000);
		expect(screen.getByText("Deployed the orders page.")).toBeTruthy();
		expect(reading()).toBeNull();
		expect(screen.getByPlaceholderText(t("team.composer.placeholder", { name: "web-lead" }))).toBeTruthy();
		// Only what a server is asked left the app for it.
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
		there.down = true;
		show(row);
		await pass(40_000);
		expect(reading()).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.unreachable", { server: "Build server" }));
		// Still away: asked again, and said again.
		const asked = there.status.mock.calls.length;
		fireEvent.click(again());
		await pass(1_000);
		expect(there.status.mock.calls.length).toBeGreaterThan(asked);
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.unreachable", { server: "Build server" }));
		// Back: the same button reads it.
		there.down = false;
		fireEvent.click(again());
		await pass(3_000);
		expect(screen.getByText("Deployed the orders page.")).toBeTruthy();
		stop();
	});

	it("keeps what was read when the server goes away, and says so with the way to try again", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(2_000);
		expect(screen.getByText("Deployed the orders page.")).toBeTruthy();
		there.down = true;
		list.again("server-1");
		await pass(1_000);
		// Not ready: it is asked now.
		expect(list.getState().sources[0].state).toBe("ready");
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
		await pass(3_000);
		expect(reading()).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.notRead"));
		// Tried again, it is read from the start.
		there.silent = false;
		fireEvent.click(again());
		await pass(2_000);
		expect(screen.getByText("Deployed the orders page.")).toBeTruthy();
		stop();
	});
});
