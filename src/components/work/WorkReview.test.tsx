// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
// Load the real viewer during suite setup. A cold module transform on a
// shared runner should not consume the interaction test's time budget.
import "@/components/scm/DiffPanel";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useWorkReview } from "@/components/work/WorkReview";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { conversationKey, type TeamListedConversation } from "@/lib/team/teamModel";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({ stat: vi.fn(), read: vi.fn() }));
vi.mock("@/lib/ipc/diffReview", async (original) => ({
	...(await original<typeof import("@/lib/ipc/diffReview")>()),
	agentDiffStat: mocks.stat,
}));
vi.mock("@/lib/scm/review/diffReviewReader", async (original) => ({
	...(await original<typeof import("@/lib/scm/review/diffReviewReader")>()),
	readDiffReview: mocks.read,
}));
vi.mock("@/components/editor/LazyCodeEditor", () => ({
	LazyCodeEditor: ({ onCursor }: { onCursor(line: number): void }) =>
		<button type="button" onClick={() => onCursor(6)}>Choose added line</button>,
}));

const local: Project = { id: "p", kind: "local", name: "project", path: "/repo", isRepo: true };
const remote: Project = { ...local, id: "r", kind: "ssh", sshHostId: "build" };
const stats = {
	baseRef: "main", mergeBase: "b",
	files: [{ path: "a.ts", added: 1, deleted: 1, oldPath: null, status: "M" }],
};
const patch = "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -9 +9 @@\n-old\n+new";
const place = (profile: string) => draftPlace(conversationKey(profile, "dm"));
const draft = (profile: string) => draftAt(useComposerDrafts.getState(), place(profile)).body;

function Fixture({ server = false, write = true, silent = false }: { server?: boolean; write?: boolean; silent?: boolean }) {
	const profile = server ? "server" : "local";
	const app: Agent = {
		id: "a", name: "developer", projectId: server ? "r" : "p", provider: "codex",
		worktreePath: "/repo", branch: "topic", sessionId: "s", sessionKind: "pty",
		...(server ? { runtimeBinding: {
			schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: "build",
			backendProfileId: "server", commandBridgeNonce: "fixture", sessionId: "s", workspaceId: "w", createIdempotencyKey: "k",
		} as const } : {}),
	};
	const row: WorkRow = {
		key: `${profile}\na`, waits: false,
		agent: { id: "a", profile, app, managed: false, leads: false, needsPerson: false, session: "live" },
		direct: {
			key: `${profile}\ndm`, conversation: "dm", source: { profile }, kind: "dm",
			with: [{ agentId: "a", principal: "dev", kind: "agent" }],
			newest: { seq: 1, atMs: 5, author: "dev", text: "", files: 0 },
			notSent: false, lastReadSeq: 1, unread: 0,
		},
	};
	const listed: TeamListedConversation = {
		key: conversationKey(profile, "dm"),
		conversation: { id: "dm", kind: "dm", visibility: "private", lastSeq: 1 },
		lastReadSeq: 1, unread: 0, mentions: 0, granted: write ? ["message.post"] : [],
	};
	const open = useWorkSideStore((state) => state.byRow.get(row.key)?.open === true);
	const review = useWorkReview(silent ? { ...row, direct: undefined } : row, silent ? undefined : listed, open);
	return <TooltipProvider>{open ? review.panel : review.action}</TooltipProvider>;
}

describe("reviewing work from a direct conversation", () => {
	beforeEach(() => {
		useStore.setState({ projects: [local, remote], agents: [] });
		useWorkSideStore.setState({ byRow: new Map() });
		useComposerDrafts.setState({ drafts: new Map() });
		mocks.stat.mockReset().mockResolvedValue(stats);
		mocks.read.mockReset().mockResolvedValue({
			target: { headCommitSha: "c", feedbackAgentId: null },
			review: { ...stats, diff: patch, worktreePath: "/repo" },
		});
	});
	afterEach(cleanup);

	it.each([false, true])("reads only the agent's checkout on demand without a conversation (server %s)", async (server) => {
		render(<Fixture server={server} silent />);
		expect(mocks.read).not.toHaveBeenCalled();
		fireEvent.click(screen.getByText(t("work.review.open")));
		fireEvent.click(await screen.findByLabelText("a.ts", {}, { timeout: 5000 }));
		expect(mocks.read).toHaveBeenCalledExactlyOnceWith(server ? "build" : null,
			expect.objectContaining({ path: "/repo", sourceSessionId: "s" }));
		fireEvent.click(screen.getByText("Choose added line"));
		expect(screen.queryByText(t("work.review.quote", { n: 9 }))).toBeNull();
		expect(useComposerDrafts.getState().drafts.size).toBe(0);
	});

	it("opens once and adds a selected line to the existing draft without posting", async () => {
		useComposerDrafts.getState().change(place("local"), () => ({ body: "Please review" }));
		render(<Fixture />);
		const title = t("work.review.files", { n: 1, base: "main" });
		const action = await screen.findByText(title);
		expect(action.parentElement?.textContent).toContain("+1 −1");
		fireEvent.click(action);
		fireEvent.click(await screen.findByLabelText("a.ts", {}, { timeout: 5000 }));
		fireEvent.click(screen.getByText("Choose added line"));
		fireEvent.click(screen.getByText(t("work.review.quote", { n: 9 })));
		expect(draft("local")).toBe("Please review\n\na.ts:9\n> +new\n");
		expect(mocks.read).toHaveBeenCalledTimes(1);
		expect(mocks.read).toHaveBeenCalledWith(null, expect.objectContaining({ path: "/repo", sourceSessionId: "s" }));
		expect(useStore.getState().diffComments.a).toBeUndefined();
	});

	it("keeps a late local read out of the remote row, and only reads the remote on click", async () => {
		let finish!: (answer: typeof stats) => void;
		mocks.stat.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
		const view = render(<Fixture />);
		await waitFor(() => expect(mocks.stat).toHaveBeenCalledOnce());
		view.rerender(<Fixture server write={false} />);
		await act(async () => finish(stats));
		expect(mocks.read).not.toHaveBeenCalled();
		fireEvent.click(screen.getByText(t("work.review.open")));
		fireEvent.click(await screen.findByLabelText("a.ts"));
		expect(mocks.read).toHaveBeenCalledWith("build", expect.objectContaining({ path: "/repo" }));
		fireEvent.click(screen.getByText("Choose added line"));
		expect(screen.queryByText(t("work.review.quote", { n: 9 }))).toBeNull();
		expect(draft("local")).toBe("");
		expect(draft("server")).toBe("");
	});

	it("hides a clean local comparison and keeps an unknown comparison reachable", async () => {
		mocks.stat.mockResolvedValueOnce({ ...stats, files: [] });
		const first = render(<Fixture />);
		await waitFor(() => expect(mocks.stat).toHaveBeenCalledOnce());
		expect(screen.queryByRole("button")).toBeNull();
		first.unmount();
		mocks.stat.mockRejectedValueOnce(new Error("offline"));
		render(<Fixture />);
		await waitFor(() => expect(mocks.stat).toHaveBeenCalledTimes(2));
		expect(screen.getByText(t("work.review.open"))).toBeTruthy();
	});
});
