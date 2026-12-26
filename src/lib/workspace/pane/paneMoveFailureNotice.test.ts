import { afterEach, beforeEach, expect, it } from "vitest";
import type { AgentChatDraftMove } from "@/lib/agents/chat/agentChatDraftTypes";
import { t } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";
import { dismissShownToasts, shownToasts } from "@/test/shownToasts";
import { tellPaneMoveFailed } from "./paneMoveFailureNotice";

const saidAt = () => shownToasts().map((toast) => toast.paneId);

/** The saved layout of a Space with these panes. */
function layout(...panelIds: string[]) {
	return {
		grid: {
			root: {
				type: "branch",
				data: [
					{
						type: "leaf",
						data: { id: "g", views: panelIds, activeView: panelIds[0] },
						size: 800,
					},
				],
				size: 600,
			},
			width: 800,
			height: 600,
			orientation: "HORIZONTAL",
		},
		panels: Object.fromEntries(
			panelIds.map((id) => [
				id,
				{ id, contentComponent: "terminal", params: { sessionId: id } },
			]),
		),
	};
}
const at = (panelId: string, fromDesktopId = "source") => ({
	panelId,
	fromDesktopId,
});

const tabAtStart = useWindowSidebarStore.getState().tab;

beforeEach(() => {
	// The window shows its Spaces, with "source" in front.
	useWindowSidebarStore.getState().setTab("spaces");
	useStore.setState({
		spaces: [
			{ id: "source", name: "Source" },
			{ id: "other", name: "Other" },
		],
		layouts: {
			source: layout("term:a", "term:b", "agent:chat"),
			other: layout("term:far"),
		},
		activeSpaceId: "source",
		chatDraftMoves: {},
	});
});
afterEach(() => {
	// Panes that are gone take back what was said at them.
	useStore.setState({ spaces: [], layouts: {}, chatDraftMoves: {} });
	dismissShownToasts();
	useWindowSidebarStore.getState().setTab(tabAtStart);
});

it("says at the pane that it was not moved, as a failure that stays", () => {
	tellPaneMoveFailed([at("term:a")]);
	expect(
		shownToasts().map((toast) => [toast.text, toast.severity, toast.paneId]),
	).toEqual([[t("workspace.paneMove.failed"), "error", "term:a"]]);
});

it("says it once for a pane whose move fails again, and keeps what another pane says", () => {
	tellPaneMoveFailed([at("term:a")]);
	const first = shownToasts()[0].id;
	tellPaneMoveFailed([at("term:a")]);
	expect(saidAt()).toEqual(["term:a"]);
	expect(shownToasts()[0].id).not.toBe(first);
	tellPaneMoveFailed([at("term:far", "other")]);
	expect(saidAt()).toEqual(["term:a", "term:far"]);
});

it("says nothing for a pane that is gone, and speaks at the first that stayed", () => {
	tellPaneMoveFailed([at("term:closed")]);
	tellPaneMoveFailed([at("term:a", "removed-space")]);
	expect(shownToasts()).toEqual([]);
	tellPaneMoveFailed([at("term:closed"), at("term:b"), at("term:a")]);
	expect(saidAt()).toEqual(["term:b"]);
});

it("speaks of all of them when several panes stayed, and of the one when the others are gone", () => {
	const said = () => shownToasts().map((toast) => [toast.text, toast.paneId]);
	tellPaneMoveFailed([at("term:a"), at("term:closed"), at("term:far", "other")]);
	expect(said()).toEqual([[t("workspace.paneMove.failedMany"), "term:a"]]);
	expect(t("workspace.paneMove.failedMany")).not.toBe(
		"workspace.paneMove.failedMany",
	);
	dismissShownToasts();
	tellPaneMoveFailed([at("term:closed"), at("term:b")]);
	expect(said()).toEqual([[t("workspace.paneMove.failed"), "term:b"]]);
});

it("does not count a Chat pane whose draft move its Space shows", () => {
	useStore.setState({
		chatDraftMoves: {
			chat: {
				role: "source",
				transfer: {
					source: { desktopId: "source", paneId: "agent:chat" },
					destination: { desktopId: "other" },
				},
			} as AgentChatDraftMove,
		},
	});
	tellPaneMoveFailed([at("agent:chat"), at("term:a")]);
	expect(shownToasts().map((toast) => [toast.text, toast.paneId])).toEqual([
		[t("workspace.paneMove.failed"), "term:a"],
	]);
});

it("takes it back when the pane leaves its Space after all", () => {
	tellPaneMoveFailed([at("term:a")]);
	tellPaneMoveFailed([at("term:far", "other")]);
	// Something else in the window changes: both panes are where they were.
	useStore.setState({ chatDraftMoves: {} });
	expect(saidAt()).toEqual(["term:a", "term:far"]);
	// The move tried again works.
	useStore.setState((state) => ({
		layouts: {
			...state.layouts,
			source: layout("term:b", "agent:chat"),
			other: layout("term:far", "term:a"),
		},
	}));
	expect(saidAt()).toEqual(["term:far"]);
	// The other pane's Space is removed.
	useStore.setState((state) => ({
		spaces: state.spaces.filter((space) => space.id !== "other"),
	}));
	expect(shownToasts()).toEqual([]);
});

it("says nothing for a Chat pane on screen whose draft move its Space shows", () => {
	const move = (
		role: AgentChatDraftMove["role"],
		from: string,
		to: string,
	) =>
		({
			role,
			transfer: {
				source: { desktopId: from, paneId: "agent:chat" },
				destination: { desktopId: to },
			},
		}) as AgentChatDraftMove;
	const tellWith = (pending: AgentChatDraftMove, activeSpaceId = "source") => {
		dismissShownToasts();
		useStore.setState({ activeSpaceId, chatDraftMoves: { chat: pending } });
		tellPaneMoveFailed([at("agent:chat")]);
		return saidAt();
	};

	// On its way out of this Space, or still arriving in it.
	expect(tellWith(move("source", "source", "other"))).toEqual([]);
	expect(tellWith(move("destination", "other", "source"))).toEqual([]);
	// A draft that already left, or a move between other Spaces, is not shown here.
	expect(tellWith(move("departed", "source", "other"))).toEqual(["agent:chat"]);
	expect(tellWith(move("source", "other", "elsewhere"))).toEqual(["agent:chat"]);
	expect(tellWith(move("destination", "source", "other"))).toEqual(["agent:chat"]);
	// A Space that is not on screen shows nothing: the press gets its answer.
	expect(tellWith(move("source", "source", "other"), "other")).toEqual([
		"agent:chat",
	]);
	useWindowSidebarStore.getState().setTab("work");
	expect(tellWith(move("source", "source", "other"))).toEqual(["agent:chat"]);
});

it("says nothing for a Chat pane dropped in from a Space not on screen, whose arriving draft the Space on screen shows", () => {
	// The pane is in the other Space, and its draft was sent ahead to this one.
	useStore.setState((state) => ({
		layouts: { ...state.layouts, other: layout("term:far", "agent:chat") },
		chatDraftMoves: {
			chat: {
				role: "destination",
				transfer: {
					source: { desktopId: "other", paneId: "agent:chat" },
					destination: { desktopId: "source" },
				},
			} as AgentChatDraftMove,
		},
	}));
	tellPaneMoveFailed([at("agent:chat", "other")]);
	expect(saidAt()).toEqual([]);
	// The same drop while the window shows another Space gets its answer.
	useStore.setState({ activeSpaceId: "other" });
	tellPaneMoveFailed([at("agent:chat", "other")]);
	expect(saidAt()).toEqual(["agent:chat"]);
});
