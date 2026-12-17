// @vitest-environment jsdom
import { act, cleanup, render, renderHook } from "@testing-library/react";
import { createDockview, type DockviewApi } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useContinuedConversationNote } from "@/components/sessions/useContinuedConversationNote";
import {
	useFollowConversationInPane,
	useFollowConversationInWork,
} from "@/components/sessions/useFollowConversation";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import {
	agentChatDraftEditable,
	agentChatDraftKey,
} from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { setLang, t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useContinuedConversationNotes } from "@/lib/sessions/recovery/continuedConversationNotes";
import { useContinuedConversations } from "@/lib/sessions/recovery/continuedConversations";
import {
	type ContinuationProof,
	useContinuationProofs,
} from "@/lib/sessions/recovery/conversationContinuationProof";
import { useConversationWriterChecks } from "@/lib/sessions/recovery/conversationWriterCheck";
import { TerminalPresentationRoleStore } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Agent } from "@/types";

const { inspect, writer } = vi.hoisted(() => ({ inspect: vi.fn(), writer: vi.fn() }));
vi.mock("@/lib/ipc", async (original) => {
	const ipc = await original<typeof import("@/lib/ipc")>();
	return { ...ipc, hmux: { ...ipc.hmux, inspectManagedConversationIdentity: inspect, conversationWriter: writer } };
});

const SPACE = "space-follow";
const agentOn = (id: string, account: string, patch: Partial<Agent> = {}) =>
	managedAgentFixture({
		id,
		name: id,
		provider: "claude",
		conversationId: "conversation-1",
		sessionId: `session-${id}`,
		credentialId: account,
		accountId: account,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			credentialId: account,
		}),
		...patch,
	});
// The founder's case: a lead moved from one Claude account to another.
const lead = agentOn("lead", "account-a", { displayName: "ai quant lead" });
const resumed = agentOn("claude-1", "account-b");
const runtime = (
	activity: HmuxAgentRuntimeState["activity"],
): HmuxAgentRuntimeState => ({
	terminalEpoch: "epoch",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	lifecycle: "running",
	activity,
	attention: "none",
	turnCompletedCount: "1",
});

let dock: DockviewApi;
let container: HTMLElement;
const shown = () =>
	dock.panels.map(({ id, params }) => [id, params?.agentRef?.agentId]);
const proofs = () => Object.values(useContinuationProofs.getState().proofs);

function continueIt(agents: Agent[] = [lead, resumed]) {
	act(() =>
		useStore.setState({
			agents,
			agentActivity: Object.fromEntries(
				agents.map(({ id }) => [id, id === "lead" ? "exited" : "waiting"]),
			),
		}),
	);
}
/** The pane's own hook, for a tree around it. */
function Following() {
	const panel = dock.getPanel("pane:lead");
	if (!panel) throw new Error("missing panel");
	useFollowConversationInPane(lead, {
		api: panel.api,
		containerApi: dock,
	} as Parameters<typeof useFollowConversationInPane>[1]);
	return null;
}
const followPane = (panelId = "pane:lead") => {
	const panel = dock.getPanel(panelId);
	if (!panel) throw new Error("missing panel");
	return renderHook(() =>
		useFollowConversationInPane(
			useStore((state) =>
				state.agents.find(({ id }) => id === panel.params?.agentRef?.agentId),
			),
			{ api: panel.api, containerApi: dock } as Parameters<
				typeof useFollowConversationInPane
			>[1],
		),
	);
};

beforeEach(() => {
	setLang("en");
	writer.mockReset().mockResolvedValue(null);
	inspect.mockReset().mockResolvedValue({
		sessionId: "session-claude-1",
		workspaceId: "workspace-1",
		providerId: "claude",
		conversationId: "conversation-1",
	});
	container = document.createElement("div");
	document.body.append(container);
	dock = createDockview(container, {
		createComponent: () => ({ element: document.createElement("div"), init() {} }),
	});
	dock.layout(1200, 800);
	useStore.setState({
		agents: [lead],
		accounts: [
			{ id: "account-a", name: "Work", provider: "claude" },
			{ id: "account-b", name: "Second", provider: "claude" },
		] as AccountProfile[],
		agentActivity: { lead: "waiting" },
		sessionAgentRuntimeState: {},
		layouts: {},
		chatDrafts: {},
		chatDraftEpochs: {},
		chatDraftMoves: {},
	});
	useContinuationProofs.setState({ proofs: {} });
	useContinuedConversationNotes.setState({ agentIds: new Set() });
	useContinuedConversations.setState({ continued: {} });
	useHiddenPanes.setState({ hidden: {} });
	useWorkViewStore.setState(WORK_VIEW_DEFAULT);
	registerDockview(SPACE, dock);
	dock.addPanel({
		id: "pane:lead",
		component: "agent",
		params: { agentRef: { agentId: "lead" } },
	});
	dock.addPanel({
		id: "pane:notes",
		component: "files",
		position: { referencePanel: "pane:lead", direction: "right" },
	});
});
afterEach(() => {
	cleanup();
	setLang("ko");
	unregisterDockview(SPACE, dock);
	dock.dispose();
	container.remove();
	useStore.setState({ agents: [], accounts: [], agentActivity: {}, layouts: {} });
});

describe("a pane whose conversation moved to another account", () => {
	it("follows it in place, keeps its size and the focus, and names the account once", async () => {
		const panel = dock.getPanel("pane:lead");
		const size = [panel?.api.width, panel?.api.height];
		const { rerender } = followPane();
		expect(dock.activePanel?.id).toBe("pane:notes");
		continueIt();
		// Not before the other session's Host says that it is this conversation.
		expect(shown()[0]).toEqual(["pane:lead", "lead"]);
		await act(async () => {});

		expect(shown()).toEqual([
			["pane:lead", "claude-1"],
			["pane:notes", undefined],
		]);
		expect([panel?.api.width, panel?.api.height]).toEqual(size);
		expect(dock.activePanel?.id).toBe("pane:notes");
		// The Space reopens on the Agent it shows now.
		expect(JSON.stringify(useStore.getState().layouts[SPACE])).toContain(
			'"agentId":"claude-1"',
		);
		rerender();

		const note = renderHook(() => useContinuedConversationNote(resumed));
		expect(note.result.current).toBe(
			t("sessions.continued.onAccount", { account: "Second" }),
		);
		expect(note.result.current).toBe("Continued on account Second");
		// Its next turn is the conversation going on: the note has done its job.
		act(() =>
			useStore.setState({
				sessionAgentRuntimeState: { "session-claude-1": runtime("working") },
			}),
		);
		expect(note.result.current).toBeUndefined();
	});

	it("says nothing when it goes on with the same account", async () => {
		followPane();
		continueIt([lead, agentOn("claude-1", "account-a")]);
		await act(async () => {});
		expect(shown()[0]).toEqual(["pane:lead", "claude-1"]);
		expect(useContinuedConversationNotes.getState().agentIds.size).toBe(0);
	});

	it("takes along what was typed and attached and not sent", async () => {
		const file = { fileName: "chart.png", dataB64: "Y2hhcnQ=" };
		const composer = (agent: Agent) => {
			const identity = nativeAgentChatDraftIdentity(agent);
			return useStore.getState().chatDrafts[agent.id]?.[
				agentChatDraftKey(identity)
			];
		};
		act(() =>
			useStore
				.getState()
				.updateChatDraft(nativeAgentChatDraftIdentity(lead), () => ({
					text: "Compare it with last week",
					attachments: [file],
				})),
		);
		const epoch = useStore.getState().chatDraftEpochs.lead ?? 0;
		followPane();
		continueIt();
		await act(async () => {});
		expect(composer(resumed)).toEqual({
			text: "Compare it with last week",
			attachments: [file],
		});
		expect(composer(lead)).toBeUndefined();
		// The ended composer's last render may not write its copy back.
		expect(
			agentChatDraftEditable(useStore.getState(), "lead", epoch),
		).toBe(false);
	});

	it.each<[string, () => void, ContinuationProof[]]>([
		[
			"the Host names another conversation",
			() => inspect.mockResolvedValue({ conversationId: "conversation-9" }),
			["unproven"],
		],
		["the Host does not answer", () => inspect.mockRejectedValue(new Error("gone")), ["unproven"]],
	])("stays where it is when %s", async (_name, arrange, expected) => {
		arrange();
		followPane();
		continueIt();
		await act(async () => {});
		expect(shown()[0]).toEqual(["pane:lead", "lead"]);
		expect(proofs()).toEqual(expected);
	});

	it("stays where it is while its own session has not ended", async () => {
		followPane();
		act(() =>
			useStore.setState({
				agents: [lead, resumed],
				agentActivity: { lead: "waiting", "claude-1": "waiting" },
			}),
		);
		await act(async () => {});
		expect(shown()[0]).toEqual(["pane:lead", "lead"]);
		expect(inspect).not.toHaveBeenCalled();
	});

	it("stays where it is when two Agents run the conversation", async () => {
		followPane();
		continueIt([lead, resumed, agentOn("claude-2", "account-a")]);
		await act(async () => {});
		expect(shown()[0]).toEqual(["pane:lead", "lead"]);
	});

	it("stays hidden, under the Agent it shows now", async () => {
		useHiddenPanes.getState().markHidden("lead", SPACE, "pane:lead");
		followPane();
		continueIt();
		await act(async () => {});
		expect(shown()[0]).toEqual(["pane:lead", "claude-1"]);
		expect(useHiddenPanes.getState().hidden).toEqual({
			"claude-1": expect.objectContaining({ paneId: "pane:lead" }),
		});
	});

	it("drops its note with the next turn although nothing showed it", async () => {
		followPane();
		continueIt();
		await act(async () => {});
		const noted = () =>
			useContinuedConversationNotes.getState().agentIds.has("claude-1");
		expect(noted()).toBe(true);
		act(() =>
			useStore.setState({
				sessionAgentRuntimeState: { "session-claude-1": runtime("working") },
			}),
		);
		expect(noted()).toBe(false);
	});

	it.each([
		["in this window", true],
		["in another window", false],
	])("does not show an Agent twice that is already open %s", async (_where, here) => {
		if (here) {
			dock.addPanel({
				id: "pane:resumed",
				component: "agent",
				params: { agentRef: { agentId: "claude-1" } },
			});
		} else {
			useStore.setState({
				layouts: {
					other: {
						grid: { root: { type: "branch", data: [] } },
						panels: {
							"pane:resumed": {
								id: "pane:resumed",
								contentComponent: "agent",
								params: { agentRef: { agentId: "claude-1" } },
							},
						},
					},
				},
			});
		}
		act(() =>
			useStore
				.getState()
				.updateChatDraft(nativeAgentChatDraftIdentity(lead), () => ({
					text: "not sent",
					attachments: [],
				})),
		);
		followPane();
		continueIt();
		await act(async () => {});
		expect(shown()[0]).toEqual(["pane:lead", "lead"]);
		// Unsent text only goes where a composer of this window shows it.
		expect(Object.keys(useStore.getState().chatDrafts)).toEqual([
			here ? "claude-1" : "lead",
		]);
	});
});

describe("a Work column whose conversation moved", () => {
	it("follows it in the selection and in its place among the pins", async () => {
		useWorkViewStore.setState({ selected: "lead", pinned: ["x", "lead", "y"] });
		renderHook(() => useFollowConversationInWork(lead));
		continueIt();
		await act(async () => {});
		expect(useWorkViewStore.getState()).toMatchObject({
			selected: "claude-1",
			pinned: ["x", "claude-1", "y"],
		});
	});

	it("reads what another window wrote about it", async () => {
		localStorage.setItem(
			"agent-ide-continued-conversations",
			JSON.stringify({
				state: { continued: { lead: { nextAgentId: "claude-1" } } },
				version: 1,
			}),
		);
		useWorkViewStore.setState({ selected: "lead", pinned: [] });
		renderHook(() => useFollowConversationInWork(lead));
		continueIt();
		await act(async () => {});
		expect(useWorkViewStore.getState().selected).toBe("lead");
		localStorage.clear();
	});

	it("leaves a person with an ended record the app moved on from before", async () => {
		// Opened from the Ended list, or restored as they left it at a relaunch:
		// nothing has been observed yet when the column mounts.
		useContinuedConversations.setState({
			continued: { lead: { nextAgentId: "claude-1" } },
		});
		useWorkViewStore.setState({ selected: "lead", pinned: ["lead", "claude-1"] });
		renderHook(() => useFollowConversationInWork(lead));
		continueIt();
		await act(async () => {});
		expect(useWorkViewStore.getState()).toMatchObject({
			selected: "lead",
			pinned: ["lead", "claude-1"],
		});
	});

	it("follows again once the Agent ran in the column", async () => {
		useContinuedConversations.setState({
			continued: { lead: { nextAgentId: "claude-0" } },
		});
		useWorkViewStore.setState({ selected: "lead", pinned: [] });
		renderHook(() => useFollowConversationInWork(lead));
		// A person resumed it there, and it ended and moved once more.
		act(() =>
			useStore.setState({
				agentActivity: { lead: "waiting" },
				sessionAgentRuntimeState: { "session-lead": runtime("waiting") },
			}),
		);
		act(() => useStore.setState({ sessionAgentRuntimeState: {} }));
		continueIt();
		await act(async () => {});
		expect(useWorkViewStore.getState().selected).toBe("claude-1");
	});

	describe("asking again who holds the conversation", () => {
		const setDocument = (state: DocumentVisibilityState) =>
			act(() => {
				Object.defineProperty(document, "visibilityState", {
					configurable: true,
					value: state,
				});
				document.dispatchEvent(new Event("visibilitychange"));
			});
		const wait = () => act(async () => vi.advanceTimersByTimeAsync(15_000));
		beforeEach(() => {
			vi.useFakeTimers();
			writer.mockReset().mockResolvedValue(null);
			useConversationWriterChecks.setState({ checks: {} });
			useStore.setState({ agentActivity: { lead: "exited" } });
		});
		afterEach(() => {
			setDocument("visible");
			vi.useRealTimers();
		});

		it("waits while the window is hidden, and asks at once when it is back", async () => {
			renderHook(() => useFollowConversationInWork(lead));
			await act(async () => {});
			expect(writer).toHaveBeenCalledTimes(1);
			await wait();
			expect(writer).toHaveBeenCalledTimes(2);
			setDocument("hidden");
			await wait();
			await wait();
			expect(writer).toHaveBeenCalledTimes(2);
			setDocument("visible");
			await act(async () => {});
			expect(writer).toHaveBeenCalledTimes(3);
		});

		it("waits while the pane's tab is behind another", async () => {
			followPane();
			await act(async () => {});
			expect(writer).toHaveBeenCalledTimes(1);
			act(() => {
				dock.addPanel({
					id: "pane:other",
					component: "agent",
					params: { agentRef: { agentId: "other" } },
					position: { referencePanel: "pane:lead", direction: "within" },
				});
			});
			await wait();
			await wait();
			expect(writer).toHaveBeenCalledTimes(1);
			act(() => dock.getPanel("pane:lead")?.api.setActive());
			await act(async () => {});
			expect(writer).toHaveBeenCalledTimes(2);
		});

		it("waits while the pane's Space is not the one on screen", async () => {
			const roles = new TerminalPresentationRoleStore();
			const inSpace = (active: boolean) => (
				<WorkspaceRuntimeProvider
					desktopId={SPACE}
					active={active}
					presentationRoleStore={roles}
					commitLayout={() => true}
				>
					<Following />
				</WorkspaceRuntimeProvider>
			);
			const view = render(inSpace(false));
			await wait();
			expect(writer).not.toHaveBeenCalled();
			view.rerender(inSpace(true));
			await act(async () => {});
			expect(writer).toHaveBeenCalledTimes(1);
		});
	});
});
