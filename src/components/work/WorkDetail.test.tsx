// @vitest-environment jsdom

import {
	act,
	cleanup,
	createEvent,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import { compactDuration } from "@/lib/ui/moment";
import { isUnclaimedEscape } from "@/lib/ui/unclaimedEscape";
import type { BackgroundWorkList } from "@/lib/ipc/conversations";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { turnWorkPreview, workPreviewOn } from "@/lib/work/workPreview";
import { publishAgentSessionLaunchSelection } from "@/lib/workspace/window/agentSessionWindowLaunchSelection";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import {
	hmuxSessionSummaryFixture,
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { chooseSelectValue } from "@/test/select";
import { pastedFile, webkitClipboard } from "@/test/webkitPaste";
import type { Agent, Project, Space } from "@/types";

const mocks = vi.hoisted(() => ({
	read: vi.fn(),
	follow: vi.fn(),
	chatSession: vi.fn(),
	terminal: vi.fn(),
	open: vi.fn(),
	revealAgent: vi.fn(),
	send: vi.fn(),
	answer: vi.fn(),
	switchCredential: vi.fn(),
	backgroundWork: vi.fn(),
	saveFiles: vi.fn(),
	resume: vi.fn(),
}));
vi.mock("@/lib/sessions/managed/managedConversationRecovery", () => ({
	recoverManagedConversationPane: (...args: unknown[]) =>
		mocks.resume(...args),
}));
vi.mock("@/lib/files/sessionFileTransfer", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/files/sessionFileTransfer")>()),
	saveTerminalSessionAttachments: (...args: unknown[]) =>
		mocks.saveFiles(...args),
}));
vi.mock("@/lib/agents/agentCredentialTransition", () => ({
	requestAgentCredentialTransition: (...args: unknown[]) =>
		mocks.switchCredential(...args),
}));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	sendNativeAgentPrompt: (...args: unknown[]) => mocks.send(...args),
	answerNativeAgentApproval: (...args: unknown[]) => mocks.answer(...args),
}));
vi.mock("@/lib/ipc/conversations", () => ({
	readProviderConversationTranscript: (...args: unknown[]) =>
		mocks.read(...args),
	followProviderConversationTranscript: (...args: unknown[]) =>
		mocks.follow(...args),
	readAgentBackgroundWork: (...args: unknown[]) =>
		mocks.backgroundWork(...args),
}));
vi.mock("@/components/agents/chat/useAgentChatSession", () => ({
	useAgentChatSession: (...args: unknown[]) => mocks.chatSession(...args),
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: (props: { sessionId: string }) => {
		mocks.terminal(props);
		return <div data-testid="terminal">{props.sessionId}</div>;
	},
}));
vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => <div>{markdown}</div>,
}));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/windows")>()),
	openAgentSessionWindow: (...args: unknown[]) => mocks.open(...args),
}));
vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/nextUpNavigation")>()),
	revealAgent: mocks.revealAgent,
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkList } from "@/components/work/WorkList";
import { WorkMain } from "@/components/work/WorkMain";
import type { WorkRow } from "@/components/work/useWorkConversations";

// app: a ── b ── c ── d (a chain four deep), and solo
// api: chatty, a Chat agent with no pane
function agent(id: string, patch: Partial<Agent> = {}, parentSession?: string) {
	return managedAgentFixture({
		id,
		name: id,
		displayName: `Agent ${id}`,
		provider: "codex",
		projectId: "p-app",
		sessionId: `s-${id}`,
		runtimeBinding: managedBindingFixture({ sessionId: `s-${id}` }),
		...(parentSession
			? { runParent: { sessionId: parentSession, workspaceId: "workspace-1" } }
			: {}),
		...patch,
	});
}

const conversationIdentity = {
	...stopFenceFixture({ terminalEpoch: "epoch-d" }),
	schemaVersion: 1 as const,
	sessionId: "s-d",
	workspaceId: "workspace-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event" as const,
	providerId: "codex" as const,
	conversationId: "conversation-d",
};

const chatty = agentFixture({
	id: "chatty",
	name: "chatty",
	displayName: "Agent chatty",
	projectId: "p-api",
	sessionId: "s-chatty",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-chatty",
	},
});

const agents: Agent[] = [
	agent("a"),
	agent("b", {}, "s-a"),
	agent("c", {}, "s-b"),
	agent(
		"d",
		{
			runtimeBinding: managedBindingFixture({
				sessionId: "s-d",
				conversationIdentity,
			}),
		},
		"s-c",
	),
	agent("solo"),
	chatty,
];

/** Where newer records begin in the fixture's transcript file. */
const at = (offset: number) => ({ offset, file: "file-d" });
const size = { textBytes: 40, toolBytes: 0 };

const transcript = {
	schemaVersion: 1,
	provider: "codex",
	conversationId: "conversation-d",
	historyComplete: true,
	finalResponse: "Fixed the flaky test",
	entries: [
		{ role: "user", text: "Fix the flaky test" },
		{ role: "agent", text: "Fixed the flaky test" },
	],
};

const noBackgroundWork: BackgroundWorkList = {
	items: [],
	counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 },
	truncated: false,
};

const idleRuntime: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-d",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	turnCompletedCount: "1",
};

/** The Host's runtime for d, with the display state it implies. */
function runtimeOfD(
	patch: Partial<HmuxAgentRuntimeState>,
	display: "waiting" | "working" | "blocked" | "signedOut" = "waiting",
) {
	act(() => {
		useStore.setState({
			sessionAgentRuntimeState: { "s-d": { ...idleRuntime, ...patch } },
		});
		useAgentAttention.setState({
			displayStates: {
				...useAgentAttention.getState().displayStates,
				d: display,
			},
		});
	});
}

/** A ready session for chatty, as the shared lease answers it. */
function chattySession(
	patch: Partial<AgentChatSessionView> = {},
	pendingRequests: AgentPendingRequestV1[] = [],
): AgentChatSessionView {
	const fixture = chatComposerSessionFixture("claude");
	const page = fixture.page!;
	return {
		...fixture,
		draftIdentity: {
			agentId: "chatty",
			backendProfileId: "local",
			interactionSessionId: "interaction-chatty",
		},
		page: {
			...page,
			binding: {
				...page.binding,
				agentId: "chatty",
				interactionSessionId: "interaction-chatty",
			},
			pendingRequests,
		},
		...patch,
	};
}

function permissionRequest(requestId: string): AgentPendingRequestV1 {
	return {
		interactionSessionId: "interaction-chatty",
		runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
		request: {
			requestId,
			kind: "permission",
			turnId: null,
			clientMessageId: "message-1",
			payload: { toolName: "Bash", input: { command: "pwd" } },
			createdAtMs: 1,
		},
	};
}

const composerOf = (scope: HTMLElement) =>
	within(scope).getByRole("textbox", {
		name: t("agents.chat.composerLabel"),
	}) as HTMLTextAreaElement;
const sendOf = (scope: HTMLElement) =>
	within(scope).getByRole("button", {
		name: t("agents.chat.send"),
	}) as HTMLButtonElement;

function column(key: string): HTMLElement {
	return document.querySelector<HTMLElement>(
		`[data-work-column="${key}"]`,
	) as HTMLElement;
}

/** A column's managed fold, when the agent manages any. */
function managedOf(key: string): HTMLElement | null {
	return within(column(key)).queryByRole("region", {
		name: t("agents.team.label"),
	});
}

function managedText(count: number, working: number): string {
	return [
		t("agents.row.manages", { n: count }),
		t("agents.row.managedWorking", { n: working }),
	].join(" · ");
}

function columnKeys(): string[] {
	return Array.from(
		document.querySelectorAll<HTMLElement>("[data-work-column]"),
	).map((element) => element.dataset.workColumn as string);
}

beforeEach(() => {
	// jsdom has no layout; expose a visible viewport to the virtualizer.
	// The old Work screen, until 0.3.1 removes it with these tests.
	if (workPreviewOn()) turnWorkPreview();
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
		function (this: HTMLElement) {
			return this.hasAttribute("data-index") ? 32 : 600;
		},
	);
	useStore.setState({
		agents,
		activeSpaceId: "space-a",
		spaces: [{ id: "space-a", name: "Main" }] as Space[],
		layouts: {},
		projects: [
			{ id: "p-app", name: "app", path: "/app", kind: "local", isRepo: true },
			{ id: "p-api", name: "api", path: "/api", kind: "local", isRepo: true },
		] as Project[],
		hmuxSessionMetadata: {},
		sessionActivity: {},
		sessionAgentRuntimeState: { "s-d": idleRuntime },
		chatDrafts: {},
	});
	useAgentAttention.setState({
		...useAgentAttention.getInitialState(),
		displayStates: { a: "working", b: "working", c: "working", d: "waiting" },
	});
	useWorkViewStore.setState(WORK_VIEW_DEFAULT);
	useWindowSidebarStore.getState().setTab("work");
	mocks.read.mockReset();
	mocks.switchCredential.mockReset();
	mocks.resume.mockReset();
	mocks.revealAgent.mockReset();
	mocks.read.mockResolvedValue(transcript);
	mocks.follow.mockReset();
	mocks.follow.mockResolvedValue(() => {});
	mocks.chatSession.mockReset();
	mocks.chatSession.mockReturnValue({
		draftIdentity: {
			agentId: "chatty",
			backendProfileId: "local",
			interactionSessionId: "interaction-chatty",
		},
		phase: "connecting",
		reconnecting: false,
		loadingOlder: false,
		readProviderHistory: async () => null,
		loadOlder: async () => {},
		retryConnection: () => {},
	});
	mocks.terminal.mockReset();
	mocks.open.mockReset();
	mocks.revealAgent.mockReset();
	mocks.send.mockReset();
	mocks.send.mockResolvedValue({ terminalEpoch: "epoch-d", recordId: "1" });
	mocks.saveFiles.mockReset();
	mocks.saveFiles.mockResolvedValue([
		"/tmp/dure-drop/0-image.png",
		"/tmp/dure-drop/1-build.log",
	]);
	mocks.answer.mockReset();
	mocks.answer.mockResolvedValue({
		terminalEpoch: "epoch-d",
		attentionId: "attention-7",
	});
	mocks.backgroundWork.mockReset();
	mocks.backgroundWork.mockResolvedValue(noBackgroundWork);
});

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	useWindowSidebarStore.getState().setTab("spaces");
});

/** Allows the request in `conversation` once its card takes an answer. */
async function allowOnceItStood(conversation: HTMLElement) {
	const allow = within(conversation).getByRole("button", {
		name: t("agents.chat.allow"),
	});
	await waitFor(() => expect(allow.getAttribute("aria-disabled")).toBeNull());
	fireEvent.click(allow);
}

describe("Work detail", () => {
	it("names the agents above it as a breadcrumb at depth four, and a crumb selects its agent", () => {
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const crumbs = screen.getByRole("navigation", {
			name: t("work.detail.managers"),
		});
		expect(
			within(crumbs)
				.getAllByRole("button")
				.map((button) => button.textContent),
		).toEqual(["Agent a", "Agent b", "Agent c"]);
		// The breadcrumb names the chain, so the row does not repeat it.
		expect(screen.queryByText("Agent a › Agent b › Agent c")).toBeNull();

		act(() => within(crumbs).getByRole("button", { name: "Agent b" }).click());
		expect(useWorkViewStore.getState().selected).toBe("b");
		expect(
			within(
				screen.getByRole("navigation", { name: t("work.detail.managers") }),
			)
				.getAllByRole("button")
				.map((button) => button.textContent),
		).toEqual(["Agent a"]);
	});

	it("drills into the agents it manages the same way at every depth", () => {
		useWorkViewStore.getState().select("a");
		render(<WorkMain />);
		for (const [manager, child, below] of [
			["a", "b", 2],
			["b", "c", 1],
		] as const) {
			const managed = within(column(manager)).getByRole("region", {
				name: t("agents.team.label"),
			});
			// Each managed row sums up what it manages in turn.
			expect(
				within(managed).getByText(t("agents.row.manages", { n: below }), {
					exact: false,
				}),
			).toBeTruthy();
			act(() => within(managed).getByText(`Agent ${child}`).click());
			expect(useWorkViewStore.getState().selected).toBe(child);
			expect(columnKeys()).toEqual([child]);
		}
		// The deepest one manages none, so it has no managed list.
		act(() =>
			within(
				within(column("c")).getByRole("region", {
					name: t("agents.team.label"),
				}),
			)
				.getByText("Agent d")
				.click(),
		);
		expect(
			within(column("d")).queryByRole("region", {
				name: t("agents.team.label"),
			}),
		).toBeNull();
	});

	it("labels the agents it manages and its conversation, says what it manages once, and shows no managed part for an agent that manages none", () => {
		useWorkViewStore.getState().select("a");
		render(<WorkMain />);
		const managed = managedOf("a") as HTMLElement;
		// The fold's line sums up the whole team below a, and only it does:
		// the card above does not say it again.
		expect(managed.querySelector("summary")?.textContent).toBe(managedText(3, 2));
		const card = column("a").querySelector("header") as HTMLElement;
		expect(card.textContent).not.toContain(
			t("agents.row.manages", { n: 3 }),
		);
		// Each row keeps to one line of what it was asked.
		expect(
			within(managed)
				.getAllByRole("button")
				.map((row) => row.getAttribute("data-variant")),
		).toEqual(["compact"]);
		const conversation = within(column("a")).getByRole("region", {
			name: t("work.conversation.label"),
		});
		// Header, managed list, then the conversation, which carries its name
		// for assistive technology but no visible heading.
		expect(
			managed.compareDocumentPosition(conversation) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();
		expect(
			within(column("a")).queryByRole("heading", {
				name: t("work.conversation.label"),
			}),
		).toBeNull();

		act(() => useWorkViewStore.getState().select("solo"));
		expect(managedOf("solo")).toBeNull();
		expect(
			within(column("solo")).getByRole("region", {
				name: t("work.conversation.label"),
			}),
		).toBeTruthy();
	});

	it("puts the detail's controls at its card's trailing edge, in keyboard order, with no line of their own", () => {
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const header = column("solo").querySelector("header") as HTMLElement;
		const card = header.querySelector('[data-slot="agent-row"]') as HTMLElement;
		// The card's frame holds its row and its controls side by side; the
		// header has nothing else to show for a top-level agent than the card
		// and the menu around it.
		const frame = card.parentElement as HTMLElement;
		expect(Array.from(header.children)).toEqual([frame.parentElement]);
		// The card itself is no button: a press on it does nothing. Its name
		// renames the agent.
		const name = within(card).getByRole("button", { name: "Agent solo" });
		const controls = within(frame)
			.getAllByRole("button")
			.filter((button) => button !== name);
		expect(controls.map((button) => button.getAttribute("aria-label"))).toEqual(
			[
				t("terminal.largeView.open"),
				t("work.detail.showInSpace"),
				t("work.detail.pin"),
				t("common.close"),
			],
		);
		// Icons only: each says what it does through its name and tooltip.
		expect(controls.every((button) => button.textContent === "")).toBe(true);
		// Tab order is document order: the card's name, its own controls,
		// then the column's, ending with the one that closes it.
		expect(within(frame).getAllByRole("button")).toEqual([name, ...controls]);
		expect(
			within(frame)
				.getAllByRole("button")
				.every((button) => button.tabIndex === 0),
		).toBe(true);
		act(() => controls[1]?.click());
		expect(mocks.revealAgent).toHaveBeenCalledWith("solo");
	});

	it("renames the agent where its card names it: Enter saves, Esc cancels", () => {
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const card = () =>
			column("solo").querySelector('header [data-slot="agent-row"]') as HTMLElement;
		const fieldLabel = t("common.agentRename.title");
		fireEvent.click(within(card()).getByRole("button", { name: "Agent solo" }));
		const field = within(card()).getByRole("textbox", {
			name: fieldLabel,
		}) as HTMLInputElement;
		// The field holds the name shown, ready to be typed over.
		expect(field.value).toBe("Agent solo");
		expect(document.activeElement).toBe(field);
		expect([field.selectionStart, field.selectionEnd]).toEqual([0, 10]);
		// The field is as wide as its text, not the card: an unseen copy of
		// the text sizes it, and follows what is typed.
		const sizer = () =>
			(field.parentElement as HTMLElement).querySelector('[aria-hidden="true"]')
				?.textContent;
		expect(sizer()).toBe("Agent solo");
		fireEvent.change(field, { target: { value: "Release lead" } });
		expect(sizer()).toBe("Release lead");
		fireEvent.keyDown(field, { key: "Enter" });
		// The one owner of display names saved it, so every surface reads it.
		expect(
			useStore.getState().agents.find((each) => each.id === "solo")?.displayName,
		).toBe("Release lead");
		const renamed = within(card()).getByRole("button", { name: "Release lead" });
		expect(document.activeElement).toBe(renamed);
		// The detail is named by the new title too.
		expect(within(column("solo")).getByRole("region", { name: "Release lead" })).toBeTruthy();

		// Esc leaves the name as it was and keeps the column open: the field
		// claims it.
		fireEvent.click(renamed);
		const again = within(card()).getByRole("textbox", { name: fieldLabel });
		fireEvent.change(again, { target: { value: "Something else" } });
		fireEvent.keyDown(again, { key: "Escape" });
		expect(
			useStore.getState().agents.find((each) => each.id === "solo")?.displayName,
		).toBe("Release lead");
		expect(column("solo")).toBeTruthy();
		expect(document.activeElement).toBe(
			within(card()).getByRole("button", { name: "Release lead" }),
		);
	});

	it("saves a renamed card when the field is left, and never pins a title that was only shown", () => {
		useStore.setState({
			agents: agents.map((each) =>
				each.id === "solo" ? { ...each, displayName: undefined } : each,
			),
		});
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const card = () =>
			column("solo").querySelector('header [data-slot="agent-row"]') as HTMLElement;
		// The automatic title the card shows: the agent's folder.
		const shown = (column("solo").querySelector("section") as HTMLElement).getAttribute(
			"aria-label",
		) as string;
		expect(shown).not.toBe("Agent solo");
		const nameButton = () => within(card()).getByRole("button", { name: shown });
		const displayName = () =>
			useStore.getState().agents.find((each) => each.id === "solo")?.displayName;
		const fieldLabel = t("common.agentRename.title");
		// Opening and closing the field over an automatic title saves nothing.
		fireEvent.click(nameButton());
		fireEvent.keyDown(within(card()).getByRole("textbox", { name: fieldLabel }), {
			key: "Enter",
		});
		expect(displayName()).toBeUndefined();
		expect(nameButton().textContent).toBe(shown);
		// An Enter that confirms an IME composition is not a save.
		fireEvent.click(nameButton());
		const field = within(card()).getByRole("textbox", { name: fieldLabel });
		fireEvent.change(field, { target: { value: "리뷰 담당" } });
		fireEvent.keyDown(field, { key: "Enter", isComposing: true });
		expect(displayName()).toBeUndefined();
		// Leaving the field saves what it holds.
		fireEvent.blur(field);
		expect(displayName()).toBe("리뷰 담당");
		expect(within(card()).getByRole("button", { name: "리뷰 담당" })).toBeTruthy();
	});

	it("renames from the card's menu in place", async () => {
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const card = column("solo").querySelector(
			'header [data-slot="agent-row"]',
		) as HTMLElement;
		fireEvent.contextMenu(card);
		fireEvent.click(
			screen.getByRole("menuitem", { name: t("common.agentRename.menu") }),
		);
		// The field opens once the menu has finished closing (its focus return
		// runs a tick later), so wait for it.
		const field = (await within(card).findByRole("textbox", {
			name: t("common.agentRename.title"),
		})) as HTMLInputElement;
		await waitFor(() => expect(document.activeElement).toBe(field));
		fireEvent.change(field, { target: { value: "From the menu" } });
		fireEvent.keyDown(field, { key: "Enter" });
		expect(
			useStore.getState().agents.find((each) => each.id === "solo")?.displayName,
		).toBe("From the menu");
	});

	it("opens the large window for the agent's pane and leaves the Work view where it was", () => {
		useStore.setState({
			spaces: [
				{ id: "space-a", name: "Main" },
				{ id: "space-b", name: "Leads" },
			] as Space[],
			layouts: {
				"space-b": {
					panels: {
						"pane-solo": {
							contentComponent: "agent",
							params: { agentRef: { agentId: "solo" } },
						},
					},
				},
			},
			activeSpaceId: "space-a",
		});
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const header = column("solo").querySelector("header") as HTMLElement;

		act(() =>
			within(header)
				.getByRole("button", { name: t("terminal.largeView.open") })
				.click(),
		);

		expect(mocks.open).toHaveBeenCalledWith(
			"solo",
			expect.any(String),
			"space-b:pane-solo",
		);
		expect(mocks.revealAgent).not.toHaveBeenCalled();
		expect({
			tab: useWindowSidebarStore.getState().tab,
			activeSpaceId: useStore.getState().activeSpaceId,
			selected: useWorkViewStore.getState().selected,
		}).toEqual({ tab: "work", activeSpaceId: "space-a", selected: "solo" });
	});

	it("folds the agents it manages once for every column, open by default", async () => {
		useWorkViewStore.setState({ pinned: ["a"], selected: "b" });
		render(<WorkMain />);
		const folds = () =>
			["a", "b"].map((key) => managedOf(key)?.querySelector("details"));
		expect(folds().map((fold) => fold?.open)).toEqual([true, true]);

		// Folding one column folds them all; only the line stays.
		fireEvent.click(managedOf("b")?.querySelector("summary") as HTMLElement);
		await waitFor(() =>
			expect(useWorkViewStore.getState().managedOpen).toBe(false),
		);
		expect(folds().map((fold) => fold?.open)).toEqual([false, false]);
		expect(within(managedOf("a") as HTMLElement).queryAllByRole("button")).toEqual(
			[],
		);
		expect(managedOf("b")?.textContent).toBe(managedText(2, 1));

		fireEvent.click(managedOf("a")?.querySelector("summary") as HTMLElement);
		await waitFor(() =>
			expect(useWorkViewStore.getState().managedOpen).toBe(true),
		);
		expect(folds().map((fold) => fold?.open)).toEqual([true, true]);
		expect(
			within(managedOf("b") as HTMLElement).getByText("Agent c"),
		).toBeTruthy();
	});

	it("keeps every agent it manages reachable when two-line rows overflow the cap, and fades where more follow", () => {
		// A lead with seven workers; four carry a second line, what each was
		// asked, as in the issue's capture.
		const workers = ["w1", "w2", "w3", "w4", "w5", "w6", "w7"];
		useStore.setState({
			agents: [
				...agents,
				agent("lead"),
				...workers.map((id) => agent(id, {}, "s-lead")),
			],
			sessionActivity: Object.fromEntries(
				["w1", "w3", "w4", "w6"].map((id) => [
					`s-${id}`,
					{ text: `Ask ${id} to check the release`, at: Date.now() },
				]),
			),
		});
		useWorkViewStore.getState().select("lead");
		render(<WorkMain />);
		const managed = managedOf("lead") as HTMLElement;
		const rows = within(managed).getAllByRole("button");
		expect(
			rows.map((row) => workers.find((id) => row.textContent?.includes(`Agent ${id}`))),
		).toEqual(workers);
		expect(
			rows.filter((row) => row.textContent?.includes("check the release")),
		).toHaveLength(4);

		// The browser caps them: the first rows fit and the rest scroll, so
		// the end where more follow says so.
		const scroller = rows[0]?.closest("ul")?.parentElement as HTMLElement;
		const layOut = (scrollTop: number) => {
			for (const [key, value] of Object.entries({
				clientHeight: 200,
				scrollHeight: 322,
				scrollTop,
			})) {
				Object.defineProperty(scroller, key, { configurable: true, value });
			}
			fireEvent.scroll(scroller);
		};
		layOut(0);
		expect(scroller.dataset.moreBelow).toBe("true");
		// Scrolled to the end, the last worker is reached and drills in.
		layOut(122);
		expect(scroller.dataset.moreBelow).toBeUndefined();
		expect(scroller.dataset.moreAbove).toBe("true");
		act(() => rows[6]?.click());
		expect(useWorkViewStore.getState().selected).toBe("w7");
	});

	it("does not repeat the lead's project on the agents it manages, unless one is in another", () => {
		useStore.setState({
			agents: [
				...agents,
				agent("lead"),
				agent("same", {}, "s-lead"),
				agent("other", { projectId: "p-api" }, "s-lead"),
			],
		});
		useWorkViewStore.getState().select("lead");
		render(<WorkMain />);
		const words = (row: HTMLElement) =>
			Array.from(row.querySelectorAll("span"))
				.filter((span) => span.children.length === 0)
				.flatMap((span) => (span.textContent ?? "").split(" · "));
		// The card says the lead's project; nothing above it does.
		const card = column("lead").querySelector(
			'header [data-slot="agent-row"]',
		) as HTMLElement;
		expect(words(card)).toContain("app");
		const managed = managedOf("lead") as HTMLElement;
		const [same, other] = within(managed).getAllByRole("button");
		expect(words(same as HTMLElement)).not.toContain("app");
		expect(words(other as HTMLElement)).toContain("api");
	});

	it("lists the other agents that manage it with where each fact comes from", () => {
		useStore.setState({
			agents: agents.map((candidate) =>
				candidate.id === "b"
					? {
							...candidate,
							runParent: {
								sessionId: "s-a",
								workspaceId: "workspace-1",
								leadAgentId: "solo",
							},
						}
					: candidate,
			),
		});
		useWorkViewStore.getState().select("b");
		render(<WorkMain />);
		const also = screen.getByText(t("work.detail.alsoManagedBy"))
			.parentElement as HTMLElement;
		expect(
			within(also).getByText(
				`(${t("work.detail.relationSource.runParentRecorded")})`,
			),
		).toBeTruthy();
		act(() => within(also).getByRole("button", { name: "Agent solo" }).click());
		expect(useWorkViewStore.getState().selected).toBe("solo");
	});

	it("shows a terminal agent's provider transcript with its composer and never mounts a terminal", async () => {
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(await within(conversation).findByText("Fix the flaky test")).toBeTruthy();
		expect(mocks.read).toHaveBeenCalledTimes(1);
		expect(mocks.read).toHaveBeenCalledWith("codex", "conversation-d", {
			includeTools: true,
		});
		// Selecting the agent shows its composer but never focuses it.
		expect(document.activeElement).not.toBe(composerOf(conversation));
		expect(mocks.terminal).not.toHaveBeenCalled();
	});

	/** Agent d's pane in Space space-a, and the launch pills it publishes. */
	const launchPaneFixture = () => {
		useStore.setState({
			layouts: {
				"space-a": {
					panels: {
						"pane-d": {
							contentComponent: "agent",
							params: { agentRef: { agentId: "d" } },
						},
					},
				},
			},
		});
		return {
			presentation: {
				loaded: true,
				hydrationError: false,
				model: "gpt-5.5",
				effort: "high",
				permissionMode: "default",
				switching: false,
				error: null,
				observedModel: null,
				catalog: { offered: true, status: "idle" },
				modelOptions: [
					{ value: "gpt-5.5", label: "GPT-5.5" },
					{ value: "gpt-5.5-mini", label: "GPT-5.5 mini" },
				],
				effortOptions: [{ value: "high", label: "High" }],
				permissionOptions: [{ value: "default", label: "Default" }],
			} satisfies AgentLaunchSelectionPresentationV1,
			run: vi.fn(async () => {}),
		};
	};

	it("offers its pane's model, effort and permissions in a terminal agent's composer, run on the pane (#2718)", async () => {
		// Its pane sits in a Space of this window and publishes its pills.
		const pane = launchPaneFixture();
		const publication = publishAgentSessionLaunchSelection("pane-d", pane);
		let disposed = false;
		try {
			useWorkViewStore.getState().select("d");
			render(<WorkMain />);
			const conversation = screen.getByRole("region", {
				name: t("work.conversation.label"),
			});
			await within(conversation).findByText("Fix the flaky test");
			const model = () =>
				within(conversation).queryByRole("combobox", {
					name: t("agents.chat.modelLabel"),
				}) as HTMLButtonElement | null;
			expect(model()?.closest("form")).toBe(
				composerOf(conversation).closest("form"),
			);
			expect(model()?.textContent).toContain("GPT-5.5");

			chooseSelectValue(model() as HTMLElement, "gpt-5.5-mini");
			expect(pane.run).toHaveBeenCalledWith({
				kind: "select",
				field: "model",
				value: "gpt-5.5-mini",
			});

			// A launch switch the pane runs locks them here too.
			act(() =>
				publication.update({
					...pane,
					presentation: { ...pane.presentation, switching: true },
				}),
			);
			expect(model()?.disabled).toBe(true);
			// So does anything else that makes the pane refuse picks, such as a
			// resume or a move to Chat.
			act(() =>
				publication.update({
					...pane,
					presentation: { ...pane.presentation, busy: true },
				}),
			);
			expect(model()?.disabled).toBe(true);
			act(() => publication.update(pane));
			expect(model()?.disabled).toBe(false);

			// Without its pane in this window, their place offers that pane.
			act(() => {
				disposed = true;
				publication.dispose();
			});
			expect(model()).toBeNull();
			expect(
				within(conversation).queryByRole("button", {
					name: t("agents.chat.launchInPane"),
				}),
			).toBeTruthy();
		} finally {
			if (!disposed) publication.dispose();
		}
	});

	it("says a terminal agent's model and effort are in its pane while that pane publishes none here, and opens it (#2718)", async () => {
		// Its pane's Space is not mounted, so nothing publishes the pills yet.
		const pane = launchPaneFixture();
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		const model = () =>
			within(conversation).queryByRole("combobox", {
				name: t("agents.chat.modelLabel"),
			});
		// Its name is the words it shows.
		const way = () =>
			within(conversation).queryByRole("button", {
				name: t("agents.chat.launchInPane"),
			});
		expect(model()).toBeNull();
		expect(way()?.closest("form")).toBe(
			composerOf(conversation).closest("form"),
		);
		expect(way()?.textContent).toContain(t("agents.chat.launchInPane"));
		fireEvent.click(way() as HTMLElement);
		expect(mocks.revealAgent).toHaveBeenCalledWith("d");

		// Once its pane is mounted and publishes, the pills take that place.
		const publication = publishAgentSessionLaunchSelection("pane-d", pane);
		try {
			await waitFor(() => expect(model()?.textContent).toContain("GPT-5.5"));
			expect(way()).toBeNull();
		} finally {
			act(() => publication.dispose());
		}
	});

	it("offers a hidden pane's model, effort and permissions, since a hidden pane stays mounted (#2718)", async () => {
		const pane = launchPaneFixture();
		// Hidden, the pane is no pane to reveal, yet it still publishes.
		useHiddenPanes.setState({
			hidden: { d: { paneId: "pane-d", desktopId: "space-a", at: 1 } },
		});
		const publication = publishAgentSessionLaunchSelection("pane-d", pane);
		try {
			useWorkViewStore.getState().select("d");
			render(<WorkMain />);
			const conversation = screen.getByRole("region", {
				name: t("work.conversation.label"),
			});
			await within(conversation).findByText("Fix the flaky test");
			const model = () =>
				within(conversation).queryByRole("combobox", {
					name: t("agents.chat.modelLabel"),
				});
			const way = () =>
				within(conversation).queryByRole("button", {
					name: t("agents.chat.launchInPane"),
				});
			expect(model()?.textContent).toContain("GPT-5.5");
			expect(way()).toBeNull();
			chooseSelectValue(model() as HTMLElement, "gpt-5.5-mini");
			expect(pane.run).toHaveBeenCalledWith({
				kind: "select",
				field: "model",
				value: "gpt-5.5-mini",
			});

			// Given to another agent, the pane its record names is not this
			// agent's: its pills are not offered here, the way to its pane is.
			act(() =>
				useStore.setState({
					layouts: {
						"space-a": {
							panels: {
								"pane-d": {
									contentComponent: "agent",
									params: { agentRef: { agentId: "a" } },
								},
							},
						},
					},
				}),
			);
			expect(model()).toBeNull();
			expect(way()).toBeTruthy();
		} finally {
			act(() => publication.dispose());
			useHiddenPanes.setState({ hidden: {} });
		}
	});

	it("sends to a terminal agent at its idle prompt through the Host", async () => {
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		fireEvent.change(composerOf(conversation), {
			target: { value: "Run it again" },
		});
		// The list's arrow keys stay the list's: typing here selects nothing.
		fireEvent.keyDown(composerOf(conversation), { key: "ArrowDown" });
		expect(useWorkViewStore.getState().selected).toBe("d");
		fireEvent.click(sendOf(conversation));
		await waitFor(() =>
			expect(mocks.send).toHaveBeenCalledWith(
				{
					agentId: "d",
					backendProfileId: "local",
					expectedTerminalEpoch: "epoch-d",
				},
				"Run it again",
			),
		);
		// The sent prompt shows until the transcript has it, and holds Send.
		expect(
			await within(conversation).findByText(
				t("agents.nativeChat.reason.pending"),
			),
		).toBeTruthy();
		expect(within(conversation).getByText("Run it again")).toBeTruthy();
		expect(composerOf(conversation).value).toBe("");
		expect(sendOf(conversation).disabled).toBe(true);
		expect(mocks.terminal).not.toHaveBeenCalled();
	});

	it("sends a terminal agent the image pasted and the file dropped into its composer, saved where its session reads them", async () => {
		// The sent message shows its files as thumbnails, which read their
		// bytes only once in view: here none comes into view.
		vi.stubGlobal(
			"IntersectionObserver",
			class {
				observe() {}
				disconnect() {}
			},
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		const composer = composerOf(conversation);
		const chips = () =>
			conversation.querySelector('[data-slot="chat-composer-attachments"]')
				?.textContent ?? "";
		// A screenshot pasted, then a log dropped in from Finder.
		const paste = createEvent.paste(composer, {
			clipboardData: webkitClipboard({
				files: [pastedFile("image.png", "image/png", [1, 2])],
			}),
		});
		await act(async () => {
			fireEvent(composer, paste);
		});
		expect(paste.defaultPrevented).toBe(true);
		const log = {
			name: "build.log",
			size: 1,
			arrayBuffer: async () => new Uint8Array([3]).buffer,
		};
		await act(async () => {
			fireEvent.drop(composer, {
				dataTransfer: { types: ["Files"], files: [log] },
			});
		});
		expect(chips()).toContain("image.png");
		expect(chips()).toContain("build.log");
		// Files alone could be sent; this one says what to look for too.
		expect(sendOf(conversation).disabled).toBe(false);
		fireEvent.change(composer, { target: { value: "Why does this fail?" } });
		fireEvent.click(sendOf(conversation));
		await waitFor(() => expect(mocks.send).toHaveBeenCalled());
		// Saved for the agent's terminal session, as a paste into it is.
		expect(mocks.saveFiles).toHaveBeenCalledWith(
			expect.objectContaining({ source: "local", sessionId: "s-d" }),
			"epoch-d",
			[
				{ fileName: "image.png", dataB64: "AQI=" },
				{ fileName: "build.log", dataB64: "Aw==" },
			],
		);
		expect(mocks.send).toHaveBeenCalledWith(
			{
				agentId: "d",
				backendProfileId: "local",
				expectedTerminalEpoch: "epoch-d",
			},
			[
				"Why does this fail?",
				"",
				"Read the attached image 1 before starting: /tmp/dure-drop/0-image.png",
				"Read the attached image 2 before starting: /tmp/dure-drop/1-build.log",
			].join("\n"),
		);
		// The draft is empty again, files too, and the sent message shows its
		// words and its files as images, not the references.
		await waitFor(() => expect(chips()).toBe(""));
		expect(composer.value).toBe("");
		expect(within(conversation).getByText("Why does this fail?")).toBeTruthy();
		expect(
			within(conversation).queryByText(/Read the attached image/),
		).toBeNull();
		// The image as a thumbnail; the log by name, marked as a file.
		expect(
			within(conversation)
				.getAllByRole("img")
				.map((image) => image.getAttribute("aria-label")),
		).toContain("0-image.png");
		const files = conversation.querySelector('[data-slot="message-files"]');
		expect(files?.textContent).toBe("1-build.log");
		vi.unstubAllGlobals();
	});

	it("keeps a terminal agent's draft and files when they cannot be saved, and says why", async () => {
		mocks.saveFiles.mockRejectedValue(
			new Error(t("files.transfer.sessionChanged")),
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		const composer = composerOf(conversation);
		await act(async () => {
			fireEvent.drop(composer, {
				dataTransfer: {
					types: ["Files"],
					files: [
						{
							name: "build.log",
							size: 1,
							arrayBuffer: async () => new Uint8Array([3]).buffer,
						},
					],
				},
			});
		});
		fireEvent.change(composer, { target: { value: "Look at this" } });
		fireEvent.click(sendOf(conversation));
		// One quiet line inside the composer, above the files it kept.
		const reason = await within(conversation).findByText(
			t("files.transfer.sessionChanged"),
		);
		const attachments = conversation.querySelector(
			'[data-slot="chat-composer-attachments"]',
		) as HTMLElement;
		expect(attachments.contains(reason)).toBe(true);
		expect(reason.getAttribute("role")).toBe("alert");
		expect(mocks.send).not.toHaveBeenCalled();
		expect(composer.value).toBe("Look at this");
		expect(attachments.textContent).toContain("build.log");
		expect(sendOf(conversation).disabled).toBe(false);
		// The next change to the draft takes the line away.
		fireEvent.change(composer, { target: { value: "Look at this again" } });
		expect(
			within(conversation).queryByText(t("files.transfer.sessionChanged")),
		).toBeNull();
	});

	it("keeps a terminal agent's draft while it works and sends nothing until its prompt is idle", async () => {
		runtimeOfD({ activity: "working" }, "working");
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		expect(
			within(conversation).getByText(t("agents.nativeChat.reason.working")),
		).toBeTruthy();
		fireEvent.change(composerOf(conversation), {
			target: { value: "Next step" },
		});
		expect(sendOf(conversation).disabled).toBe(true);
		fireEvent.keyDown(composerOf(conversation), { key: "Enter" });
		expect(mocks.send).not.toHaveBeenCalled();
		expect(composerOf(conversation).value).toBe("Next step");

		runtimeOfD({ turnCompletedCount: "2" });
		await waitFor(() => expect(sendOf(conversation).disabled).toBe(false));
		expect(composerOf(conversation).value).toBe("Next step");
	});

	it("follows a working terminal agent's transcript as the provider writes it", async () => {
		const unfollow = vi.fn();
		let report: (message: { kind: string }) => void = () => {};
		mocks.follow.mockImplementation(
			async (
				_provider: string,
				_id: string,
				onMessage: (message: { kind: string }) => void,
			) => {
				report = onMessage;
				return unfollow;
			},
		);
		mocks.read.mockImplementation(
			async (
				_provider: string,
				_id: string,
				options: { after?: { offset: number; file: string } },
			) =>
				options.after === undefined
					? { ...transcript, finalResponse: null, newerCursor: at(100), size }
					: options.after.offset === 100
						? {
								...transcript,
								entries: [{ role: "agent", text: "Running the suite" }],
								newerCursor: at(160),
								size,
							}
						: { ...transcript, entries: [], newerCursor: options.after, size },
		);
		runtimeOfD({ activity: "working" }, "working");
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		await waitFor(() =>
			expect(mocks.follow).toHaveBeenCalledWith(
				"codex",
				"conversation-d",
				expect.any(Function),
			),
		);
		// While it works, the conversation's one live line says so.
		expect(conversation.querySelectorAll(".chat-shimmer")).toHaveLength(1);
		act(() => report({ kind: "changed" }));
		expect(
			await within(conversation).findByText("Running the suite"),
		).toBeTruthy();
		// Only what was appended is read again, never the whole transcript.
		expect(mocks.read).toHaveBeenCalledWith("codex", "conversation-d", {
			includeTools: true,
			after: at(100),
		});
		expect(
			mocks.read.mock.calls.filter(
				([, , options]) => (options as { after?: unknown }).after === undefined,
			),
		).toHaveLength(1);

		// An idle agent is not followed, and the live line goes with its turn.
		runtimeOfD({ turnCompletedCount: "2" });
		await waitFor(() => expect(unfollow).toHaveBeenCalled());
		expect(conversation.querySelectorAll(".chat-shimmer")).toHaveLength(0);
	});

	it("follows a new conversation once its provider writes the transcript", async () => {
		vi.useFakeTimers({ shouldAdvanceTime: true });
		let written = false;
		mocks.read.mockImplementation(async () => {
			if (!written) throw new Error("provider transcript is not written yet");
			return { ...transcript, finalResponse: null, newerCursor: at(80), size };
		});
		mocks.follow.mockImplementation(async () => {
			if (!written) {
				throw { code: "transcript_follow_not_found", message: "not yet" };
			}
			return () => {};
		});
		runtimeOfD({ activity: "working" }, "working");
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect((await within(conversation).findByTestId("terminal")).textContent).toBe("s-d");

		written = true;
		await act(() => vi.advanceTimersByTimeAsync(1_000));
		// The turn is still running: the follow's first read is the whole one.
		expect(
			await within(conversation).findByText("Fix the flaky test"),
		).toBeTruthy();
		expect(within(conversation).queryByTestId("terminal")).toBeNull();
		vi.useRealTimers();
	});

	it("answers a terminal agent's approval from the column", async () => {
		runtimeOfD(
			{
				attention: "approval_required",
				attentionId: "attention-7",
				approvalRequest: {
					toolName: "Bash",
					summary: "cargo test -p dure",
					choices: ["approve", "deny"],
					dialogName: "approve Bash: cargo test -p dure",
				},
			},
			"blocked",
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(
			await within(conversation).findByText(
				t("agents.nativeChat.approval.title", { tool: "Bash" }),
			),
		).toBeTruthy();
		expect(within(conversation).getByText("cargo test -p dure")).toBeTruthy();
		expect(sendOf(conversation).disabled).toBe(true);
		await allowOnceItStood(conversation);
		await waitFor(() =>
			expect(mocks.answer).toHaveBeenCalledWith(
				{
					agentId: "d",
					backendProfileId: "local",
					expectedTerminalEpoch: "epoch-d",
				},
				"attention-7",
				"approve",
			),
		);
	});

	it("sends what the column cannot answer to the large window", async () => {
		runtimeOfD({ attention: "input_required" }, "blocked");
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(
			await within(conversation).findByText(
				t("agents.nativeChat.reason.attention"),
			),
		).toBeTruthy();
		expect(sendOf(conversation).disabled).toBe(true);
		act(() =>
			within(conversation)
				.getByRole("button", {
					name: t("agents.finalResponse.continueInTerminal"),
				})
				.click(),
		);
		expect(mocks.open).toHaveBeenCalledWith("d", "Agent d", undefined);
		expect(mocks.terminal).not.toHaveBeenCalled();
	});

	it("uses the bound terminal without offering a prompt while the runtime projection is missing or not running", () => {
		for (const runtime of [
			{ ...idleRuntime, lifecycle: "exited" as const },
			{ ...idleRuntime, lifecycle: "starting" as const },
			undefined,
		]) {
			act(() =>
				useStore.setState({
					sessionAgentRuntimeState: runtime ? { "s-d": runtime } : {},
				}),
			);
			useWorkViewStore.getState().select("d");
			const mounted = render(<WorkMain />);
			const conversation = screen.getByRole("region", {
				name: t("work.conversation.label"),
			});
			expect(within(conversation).getByTestId("terminal").textContent).toBe("s-d");
			expect(within(conversation).queryByRole("textbox")).toBeNull();
			expect(
				within(conversation).queryByRole("button", {
					name: t("terminal.largeView.open"),
				}),
			).toBeNull();
			mounted.unmount();
		}
		expect(mocks.send).not.toHaveBeenCalled();
	});

	it("shows an ended terminal agent's last conversation once, read only, and says it ended", async () => {
		const ended = () =>
			act(() =>
				useAgentAttention.setState({
					displayStates: {
						...useAgentAttention.getState().displayStates,
						d: "exited",
					},
				}),
			);
		// The Host no longer has d's session, and d reads Exited.
		act(() => useStore.setState({ sessionAgentRuntimeState: {} }));
		ended();
		useWorkViewStore.getState().select("d");
		const mounted = render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(
			await within(conversation).findByText("Fix the flaky test"),
		).toBeTruthy();
		expect(mocks.read).toHaveBeenCalledWith("codex", "conversation-d", {
			includeTools: true,
		});
		// In place of the composer, the end bar its pane shows, with Resume.
		expect(within(conversation).queryByRole("textbox")).toBeNull();
		expect(within(conversation).getByRole("status").textContent).toBe(
			t("sessions.recovery.ended"),
		);
		act(() =>
			within(conversation)
				.getByRole("button", { name: t("terminal.recovery.resume") })
				.click(),
		);
		expect(mocks.resume).toHaveBeenCalledWith(
			"d",
			"agent:d",
			"conversation-d",
		);
		// Nothing moves an ended conversation's cursor: its own Host record
		// changing, or anything around it, reads nothing new.
		for (const revision of ["2", "3"]) {
			act(() =>
				useStore.setState({
					sessionAgentRuntimeState: {
						"s-d": { ...idleRuntime, lifecycle: "exited", revision },
						"s-a": { ...idleRuntime, activity: "working", revision },
					},
				}),
			);
			ended();
			mounted.rerender(<WorkMain />);
		}
		await within(conversation).findByText("Fix the flaky test");
		expect(mocks.read).toHaveBeenCalledTimes(1);
		expect(mocks.terminal).not.toHaveBeenCalled();
	});

	it("offers the sign-in first when the provider ended at its sign-in screen, as the pane does", async () => {
		act(() => {
			useStore.setState({
				sessionAgentRuntimeState: {},
				hmuxSessionMetadata: {
					[hmuxSessionMetadataKey("workspace-1", "s-d")]: {
						...hmuxSessionSummaryFixture({ sessionId: "s-d", lifecycle: "exited" }),
						failure: { code: "provider_exited_at_sign_in", message: "signed out" },
					} as never,
				},
			});
			useAgentAttention.setState({
				displayStates: {
					...useAgentAttention.getState().displayStates,
					d: "exited",
				},
			});
		});
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		expect(within(conversation).getByRole("status").textContent).toBe(
			t("terminal.recovery.signInBodyUnnamed"),
		);
		act(() =>
			within(conversation)
				.getByRole("button", { name: t("agents.chat.recovery.signIn") })
				.click(),
		);
		expect(mocks.revealAgent).toHaveBeenCalledWith("d");
		expect(mocks.resume).not.toHaveBeenCalled();
	});

	it("names the running Agent an ended agent's conversation continues in, and selects it", async () => {
		// dure runs resume --conversation continued d's conversation in e.
		const continuing = agent("e", { conversationId: "conversation-d" });
		const endD = () =>
			act(() => {
				useStore.setState({
					agents: [...agents, continuing],
					sessionAgentRuntimeState: { "s-e": idleRuntime },
				});
				useAgentAttention.setState({
					displayStates: {
						...useAgentAttention.getState().displayStates,
						d: "exited",
						e: "waiting",
					},
				});
			});
		endD();
		useWorkViewStore.getState().select("d");
		const mounted = render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		// One sentence, whose name is the way there, and no Resume that e's
		// hold on the conversation would refuse.
		expect(within(conversation).getByRole("status").textContent).toBe(
			t("terminal.recovery.continuesBody", { name: "Agent e" }),
		);
		expect(
			within(conversation).queryByRole("button", {
				name: t("terminal.recovery.resume"),
			}),
		).toBeNull();
		const show = within(conversation).getByRole("button", {
			name: t("terminal.recovery.showAgent", { name: "Agent e" }),
		});
		expect(show.textContent).toBe("Agent e");
		// Inline text, not a <button>: a button lays out as one box, so a long
		// name could not break between words with the sentence or keep its
		// period at the end of its last line.
		expect(show.tagName).toBe("SPAN");
		expect(show.tabIndex).toBe(0);
		// From the keyboard as well as the pointer.
		act(() => {
			show.focus();
			show.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
			);
		});
		expect(useWorkViewStore.getState().selected).toBe("e");
		act(() => useWorkViewStore.getState().select("d"));
		await within(
			screen.getByRole("region", { name: t("work.conversation.label") }),
		).findByText("Fix the flaky test");
		act(() =>
			within(screen.getByRole("region", { name: t("work.conversation.label") }))
				.getByRole("button", {
					name: t("terminal.recovery.showAgent", { name: "Agent e" }),
				})
				.click(),
		);
		expect(useWorkViewStore.getState().selected).toBe("e");
		expect(mocks.revealAgent).not.toHaveBeenCalled();

		// Once e ends too, nothing else writes the conversation: d can resume.
		act(() => {
			useStore.setState({
				sessionAgentRuntimeState: {
					"s-e": { ...idleRuntime, lifecycle: "exited" },
				},
			});
			useAgentAttention.setState({
				displayStates: {
					...useAgentAttention.getState().displayStates,
					e: "exited",
				},
			});
			useWorkViewStore.getState().select("d");
		});
		mounted.rerender(<WorkMain />);
		const reread = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(reread).findByText("Fix the flaky test");
		expect(within(reread).getByRole("status").textContent).toBe(
			t("sessions.recovery.ended"),
		);
	});

	it("shows the live terminal when a transcript read fails", async () => {
		mocks.read.mockReset();
		mocks.read.mockRejectedValue(
			new Error("read provider transcript: Permission denied (os error 13)"),
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect((await within(conversation).findByTestId("terminal")).textContent).toBe("s-d");
		expect(within(conversation).queryByRole("textbox")).toBeNull();
		expect(mocks.open).not.toHaveBeenCalled();
	});

	it.each(["slow", "empty"])("uses the terminal for a %s first read", async (kind) => {
		mocks.read.mockReturnValueOnce(kind === "slow"
			? new Promise(() => {})
			: Promise.resolve({ ...transcript, entries: [], finalResponse: null }));
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		expect((await screen.findByTestId("terminal")).textContent).toBe("s-d");
		expect(mocks.read).toHaveBeenCalled();
	});

	it("does not use a saved conversation as proof that an unobserved session ended", () => {
		useStore.setState({ agentActivity: {}, sessionAgentRuntimeState: {} });
		useAgentAttention.setState({ displayStates: {} });
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		expect(screen.getByTestId("terminal").textContent).toBe("s-d");
		expect(mocks.read).not.toHaveBeenCalled();
	});

	it("keeps recovery when an ended agent's history is gone and never reattaches it", async () => {
		const show = async (error: Error) => {
			mocks.read.mockReset();
			mocks.read.mockRejectedValue(error);
			act(() => {
				useStore.setState({ sessionAgentRuntimeState: {} });
				useAgentAttention.setState({
					displayStates: {
						...useAgentAttention.getState().displayStates,
						d: "exited",
					},
				});
			});
			useWorkViewStore.getState().select("d");
			const mounted = render(<WorkMain />);
			const conversation = screen.getByRole("region", {
				name: t("work.conversation.label"),
			});
			await waitFor(() => expect(mocks.read).toHaveBeenCalled());
			return { mounted, conversation };
		};
		const gone = await show(
			new Error("provider conversation was not found"),
		);
		expect(
			await within(gone.conversation).findByText(t("sessions.recovery.ended")),
		).toBeTruthy();
		expect(mocks.terminal).not.toHaveBeenCalled();
		expect(within(gone.conversation).queryByRole("alert")).toBeNull();
		gone.mounted.unmount();

		// Any other failure is reported, still without a composer.
		const unreadable = await show(
			new Error("read provider transcript: Permission denied (os error 13)"),
		);
		expect(
			await within(unreadable.conversation).findByRole("alert"),
		).toBeTruthy();
		expect(
			within(unreadable.conversation).getByText(
				t("agents.nativeChat.transcriptUnavailable"),
			),
		).toBeTruthy();
		expect(within(unreadable.conversation).queryByRole("textbox")).toBeNull();
	});

	it("says what holds a signed-out agent where its composer would be, and switches its account from the detail", async () => {
		const account = {
			id: "account-work",
			provider: "codex" as const,
			name: "Work",
			dir: "/credentials/codex-work",
		};
		act(() => useStore.setState({ accounts: [account] }));
		mocks.switchCredential.mockResolvedValue({
			kind: "completed",
			conversationId: "conversation-d",
		});
		runtimeOfD(
			{
				activity: "waiting",
				attention: "input_required",
				attentionId: "attention-sign-in",
				startupGate: "login",
			},
			"signedOut",
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(
			await within(conversation).findByText(
				t("agents.status.signedOutGuidance"),
			),
		).toBeTruthy();
		// A signed-out provider takes no prompt: no composer.
		expect(within(conversation).queryByRole("textbox")).toBeNull();
		fireEvent.pointerDown(
			screen.getByRole("button", { name: t("common.paneAccount") }),
			{ button: 0, ctrlKey: false, pointerType: "mouse" },
		);
		fireEvent.click(await screen.findByRole("menuitem", { name: /Work/ }));
		await waitFor(() =>
			expect(mocks.switchCredential).toHaveBeenCalledWith(
				expect.objectContaining({
					agentId: "d",
					targetCredentialId: "account-work",
				}),
			),
		);
	});

	it("keeps an open account menu when the agent signs in from its terminal meanwhile", async () => {
		act(() =>
			useStore.setState({
				accounts: [
					{
						id: "account-work",
						provider: "codex" as const,
						name: "Work",
						dir: "/credentials/codex-work",
					},
				],
			}),
		);
		mocks.switchCredential.mockResolvedValue({
			kind: "completed",
			conversationId: "conversation-d",
		});
		runtimeOfD(
			{
				activity: "waiting",
				attention: "input_required",
				attentionId: "attention-sign-in",
				startupGate: "login",
			},
			"signedOut",
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		fireEvent.pointerDown(
			await screen.findByRole("button", { name: t("common.paneAccount") }),
			{ button: 0, ctrlKey: false, pointerType: "mouse" },
		);
		const work = await screen.findByRole("menuitem", { name: /Work/ });
		// The sign-in in the terminal succeeds while the menu is open.
		runtimeOfD({ activity: "waiting", attention: "none" });
		expect(screen.getByRole("menuitem", { name: /Work/ })).toBe(work);
		fireEvent.click(work);
		await waitFor(() =>
			expect(mocks.switchCredential).toHaveBeenCalledWith(
				expect.objectContaining({
					agentId: "d",
					targetCredentialId: "account-work",
				}),
			),
		);
	});

	it("offers no account switch beside Show in Space unless the agent is signed out", () => {
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		expect(
			screen.queryByRole("button", { name: t("common.paneAccount") }),
		).toBeNull();
	});

	it("shows a signed-in agent's account switch while a switch it started is pending", async () => {
		act(() =>
			useStore.setState((state) => ({
				accounts: [
					{
						id: "account-work",
						provider: "codex" as const,
						name: "Work",
						dir: "/credentials/codex-work",
					},
				],
				agents: state.agents.map((entry) =>
					entry.id === "d"
						? {
								...entry,
								pendingCredentialSwitch: {
									schemaVersion: 1,
									requestId: "switch-d",
									targetCredentialId: "account-work",
									sourceCredentialId: null,
								} as Agent["pendingCredentialSwitch"],
							}
						: entry,
				),
			})),
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		expect(
			await screen.findByRole("button", {
				name: t("agents.account.switchAfterTurn", { name: "Work" }),
			}),
		).toBeTruthy();
	});

	it("leaves a signed-out SSH agent's account to its pane, which signs in on the host", async () => {
		act(() =>
			useStore.setState((state) => ({
				agents: state.agents.map((entry) =>
					entry.id === "d" && entry.runtimeBinding
						? ({
								...entry,
								runtimeBinding: {
									...entry.runtimeBinding,
									source: "ssh",
									hostId: "host-build",
								},
							} as Agent)
						: entry,
				),
			})),
		);
		runtimeOfD(
			{
				activity: "waiting",
				attention: "input_required",
				attentionId: "attention-sign-in",
				startupGate: "login",
			},
			"signedOut",
		);
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		expect(
			await screen.findByText(t("agents.status.signedOutGuidance")),
		).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("common.paneAccount") }),
		).toBeNull();
	});

	it("shows the bound local terminal in place even without a Space pane", () => {
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(within(conversation).getByTestId("terminal").textContent).toBe("s-solo");
		expect(mocks.terminal).toHaveBeenCalledWith(expect.objectContaining({
			sessionId: "s-solo",
			surfaceId: "work-terminal:solo",
			kind: "pty",
			providerHint: "codex",
			binding: managedBindingFixture({ sessionId: "s-solo" }),
		}));
		expect(mocks.open).not.toHaveBeenCalled();
		expect(mocks.read).not.toHaveBeenCalled();
	});

	it("keeps the remote binding and never guesses a replacement if it stops matching", () => {
		const binding = {
			...managedBindingFixture({ sessionId: "s-remote" }),
			source: "ssh" as const,
			hostId: "build",
			createIdempotencyKey: "create-remote",
			commandBridgeNonce: "bridge",
		};
		const remote = agent("remote", { sessionKind: "ssh", provider: "pi", runtimeBinding: binding });
		useStore.setState({ agents: [remote] });
		useWorkViewStore.getState().select(remote.id);
		render(<WorkMain />);
		expect(mocks.terminal).toHaveBeenCalledWith(expect.objectContaining({
			sessionId: binding.sessionId, binding, kind: "ssh", providerHint: "pi",
		}));
		mocks.terminal.mockClear();
		act(() => useStore.setState({ agents: [{ ...remote, sessionId: "another" }] }));
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(mocks.terminal).not.toHaveBeenCalled();
	});

	it("reads a Chat agent's conversation through the shared session lease", () => {
		useWorkViewStore.getState().select("chatty");
		render(<WorkMain />);
		expect(mocks.chatSession).toHaveBeenCalledWith("chatty", chatty.interactionProfile);
		expect(screen.getByText(t("agents.chat.connecting"))).toBeTruthy();
		expect(mocks.terminal).not.toHaveBeenCalled();
	});

	it.each(["waiting_owner", "stop_requested", "unconfirmed"])(
		"renders remote %s evidence without inferring a result",
		(delivery) => {
			const running = chattySession();
			const page = running.page!;
			page.place = { kind: "cloud" };
			page.binding.providerId = "antigravity";
			page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
			running.activeTurn = page.activeTurn;
			page.rows = [{
				cursor: page.rows[0].cursor,
				item: {
					...page.rows[0].item,
					...page.activeTurn,
					body: {
						type: "provider_evidence",
						namespace: "antigravity",
						kind: "cloud_delivery",
						value: { delivery },
					},
				},
			}];
			mocks.chatSession.mockReturnValue(running);
			useWorkViewStore.getState().select("chatty");
			render(<WorkMain />);
			expect(screen.getByText(t(`work.cloud.remote.${delivery}`))).toBeTruthy();
			expect(screen.queryByText(t("work.cloud.remote.result"))).toBeNull();
			expect(screen.queryByText(t("work.cloud.remote.canceled"))).toBeNull();
		},
	);

	it("shows where to stop a Claude cloud session and waits for a GitHub result", () => {
		const running = chattySession();
		const page = running.page!;
		page.place = { kind: "cloud" };
		page.binding.providerConversationRef = "session_fixture";
		page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		running.activeTurn = page.activeTurn;
		mocks.chatSession.mockReturnValue(running);
		useWorkViewStore.getState().select("chatty");
		const mounted = render(<WorkMain />);
		expect(screen.getByText(t("work.cloud.claudeWorking"))).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("work.cloud.claudeOpen") }),
		).toBeTruthy();
		expect(screen.getByText(t("work.cloud.claudeStop"))).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.chat.interrupt") }),
		).toBeNull();
		expect(
			screen.queryByRole("button", { name: t("work.cloud.claudeResult") }),
		).toBeNull();
		mounted.unmount();

		const result = {
			...page.rows[0].item,
			...page.activeTurn,
			body: {
				type: "message",
				role: "assistant",
				markdown: "<https://github.com/sample/repo/pull/8>",
			},
		} as const;
		mocks.chatSession.mockReturnValue(
			chattySession({
				page: {
					...page,
					activeTurn: null,
					rows: [{ cursor: page.rows[0].cursor, item: result }],
				},
			}),
		);
		render(<WorkMain />);
		expect(screen.queryByText(t("work.cloud.claudeWorking"))).toBeNull();
		expect(
			screen.getByRole("button", { name: t("work.cloud.claudeResult") }),
		).toBeTruthy();
	});

	it("sends to a Chat agent whether or not a turn runs", () => {
		const idle = chattySession();
		mocks.chatSession.mockReturnValue(idle);
		useWorkViewStore.getState().select("chatty");
		const mounted = render(<WorkMain />);
		let conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(document.activeElement).not.toBe(composerOf(conversation));
		fireEvent.change(composerOf(conversation), { target: { value: "Hello" } });
		fireEvent.keyDown(composerOf(conversation), { key: "Enter" });
		expect(idle.send).toHaveBeenCalledWith("Hello", expect.any(Function));
		mounted.unmount();

		const running = chattySession({
			activeTurn: { turnId: "turn-1", clientMessageId: "message-1" },
		});
		mocks.chatSession.mockReturnValue(running);
		render(<WorkMain />);
		conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		fireEvent.change(composerOf(conversation), {
			target: { value: "Also check the docs" },
		});
		fireEvent.keyDown(composerOf(conversation), { key: "Enter" });
		expect(running.send).toHaveBeenCalledWith("Also check the docs", expect.any(Function));
		expect(mocks.terminal).not.toHaveBeenCalled();
	});

	it("offers a Chat agent's pane's model, effort and permissions in its composer, run on the pane (#2718)", () => {
		mocks.chatSession.mockReturnValue(chattySession());
		const pane = launchPaneFixture();
		const { presentation, run } = pane;
		// Its pane in Space space-a, in place of agent d's.
		useStore.setState({
			layouts: {
				"space-a": {
					panels: {
						"pane-chatty": {
							contentComponent: "agent",
							params: { agentRef: { agentId: "chatty" } },
						},
					},
				},
			},
		});
		const publication = publishAgentSessionLaunchSelection("pane-chatty", pane);
		let disposed = false;
		try {
			useWorkViewStore.getState().select("chatty");
			render(<WorkMain />);
			const conversation = screen.getByRole("region", {
				name: t("work.conversation.label"),
			});
			const model = () =>
				within(conversation).queryByRole("combobox", {
					name: t("agents.chat.modelLabel"),
				}) as HTMLButtonElement | null;
			expect(model()?.closest("form")).toBe(
				composerOf(conversation).closest("form"),
			);
			expect(model()?.textContent).toContain("GPT-5.5");

			chooseSelectValue(model() as HTMLElement, "gpt-5.5-mini");
			expect(run).toHaveBeenCalledWith({
				kind: "select",
				field: "model",
				value: "gpt-5.5-mini",
			});

			// What makes the pane refuse picks locks them here too.
			act(() =>
				publication.update({
					...pane,
					presentation: { ...presentation, busy: true },
				}),
			);
			expect(model()?.disabled).toBe(true);

			// Without its pane in this window, their place offers that pane.
			act(() => {
				disposed = true;
				publication.dispose();
			});
			expect(model()).toBeNull();
			fireEvent.click(
				within(conversation).getByRole("button", {
					name: t("agents.chat.launchInPane"),
				}),
			);
			expect(mocks.revealAgent).toHaveBeenCalledWith("chatty");
		} finally {
			if (!disposed) publication.dispose();
		}
	});

	it("answers a Chat agent's pending request in the column, without a team line", async () => {
		// chatty manages one agent, so a team line would have something to show.
		useStore.setState({
			agents: [
				...agents,
				agent("helper", {
					projectId: "p-api",
					runParent: {
						sessionId: "s-unknown",
						workspaceId: "workspace-1",
						leadAgentId: "chatty",
					},
				}),
			],
		});
		const asking = chattySession({}, [permissionRequest("request-1")]);
		mocks.chatSession.mockReturnValue(asking);
		useWorkViewStore.getState().select("chatty");
		render(<WorkMain />);
		const conversation = screen.getByRole("region", {
			name: t("work.conversation.label"),
		});
		await allowOnceItStood(conversation);
		expect(asking.answerPending).toHaveBeenCalledWith("request-1", {
			decision: "allow",
		});
		// The managed list above is the column's team.
		expect(
			within(column("chatty")).getByRole("region", {
				name: t("agents.team.label"),
			}),
		).toBeTruthy();
		expect(
			column("chatty").querySelector('[data-slot="agent-team-line"]'),
		).toBeNull();
		expect(composerOf(conversation)).toBeTruthy();
	});
});

describe("the work an agent runs in its own session", () => {
	const MINUTE = 60_000;
	/** Two subagents and a shell were started; one subagent hit a limit. */
	function backgroundWork(now: number): BackgroundWorkList {
		return {
			items: [
				{
					id: "a1",
					kind: "subagent",
					label: "Port the parser",
					startedUnixMs: now - 10 * MINUTE,
					lastActivityUnixMs: now - 2 * MINUTE,
				},
				{
					id: "b1",
					kind: "shell",
					label: "Watch CI",
					startedUnixMs: now - 4 * MINUTE,
				},
			],
			counts: { subagents: 1, workflows: 0, shells: 1, monitors: 0 },
			truncated: false,
			ended: [
				{
					id: "a2",
					kind: "subagent",
					label: "Port the lexer",
					startedUnixMs: now - 10 * MINUTE,
					end: { outcome: "failed", endedUnixMs: now - 3 * MINUTE },
				},
			],
		};
	}

	it("folds under the agent above its conversation, naming each piece, where it stands and when it last did something", async () => {
		mocks.backgroundWork.mockResolvedValue(backgroundWork(Date.now()));
		runtimeOfD({ activity: "working" }, "working");
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		const work = await within(column("d")).findByRole("region", {
			name: t("agents.backgroundWork.label"),
		});
		expect(mocks.backgroundWork).toHaveBeenCalledWith("workspace-1", "s-d");
		const conversation = within(column("d")).getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(
			work.compareDocumentPosition(conversation) &
				Node.DOCUMENT_POSITION_FOLLOWING,
		).toBeTruthy();

		// Folded to one line that sums it up.
		const fold = work.querySelector("details") as HTMLDetailsElement;
		expect(fold.open).toBe(false);
		expect(fold.querySelector("summary")?.textContent).toBe(
			[
				t("agents.backgroundWork.running", { n: 2 }),
				t("work.backgroundWork.failed", { n: 1 }),
			].join(" · "),
		);
		fireEvent.click(fold.querySelector("summary") as HTMLElement);
		expect(fold.open).toBe(true);
		const minutesAgo = (n: number) => t("common.time.minutesAgo", { n });
		expect(
			within(work)
				.getAllByRole("listitem")
				.map((row) => [row.dataset.status, row.textContent]),
		).toEqual([
			[
				"running",
				`Port the parser${t("agents.backgroundWork.kind.subagent")}${t("work.backgroundWork.activeAgo", { age: minutesAgo(2) })}`,
			],
			[
				"running",
				`Watch CI${t("agents.backgroundWork.kind.shell")}${t("work.backgroundWork.runningFor", { elapsed: compactDuration([[4, "minute"]]) })}`,
			],
			[
				"failed",
				`Port the lexer${t("agents.backgroundWork.kind.subagent")}${t("work.backgroundWork.failedAgo", { age: minutesAgo(3) })}`,
			],
		]);
		expect(
			within(work).getByText(t("work.backgroundWork.readOnly")),
		).toBeTruthy();
	});

	it("shows nothing and reads nothing while the agent is idle", async () => {
		mocks.backgroundWork.mockResolvedValue(backgroundWork(Date.now()));
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		await within(column("d")).findByText("Fix the flaky test");
		expect(mocks.backgroundWork).not.toHaveBeenCalled();
		expect(
			within(column("d")).queryByRole("region", {
				name: t("agents.backgroundWork.label"),
			}),
		).toBeNull();
	});

	it("shows nothing once none of it runs, even with work that ended", async () => {
		const { ended } = backgroundWork(Date.now());
		mocks.backgroundWork.mockResolvedValue({ ...noBackgroundWork, ended });
		runtimeOfD({ activity: "working" }, "working");
		useWorkViewStore.getState().select("d");
		render(<WorkMain />);
		await waitFor(() => expect(mocks.backgroundWork).toHaveBeenCalled());
		await within(column("d")).findByText("Fix the flaky test");
		expect(
			within(column("d")).queryByRole("region", {
				name: t("agents.backgroundWork.label"),
			}),
		).toBeNull();
	});
});

describe("pinned columns", () => {
	it("pins agents side by side, with the selection after them", () => {
		useWorkViewStore.getState().select("a");
		render(<WorkMain />);
		act(() =>
			within(column("a"))
				.getByRole("button", { name: t("work.detail.pin") })
				.click(),
		);
		expect(useWorkViewStore.getState().pinned).toEqual(["a"]);
		expect(columnKeys()).toEqual(["a"]);

		act(() => useWorkViewStore.getState().select("chatty"));
		expect(columnKeys()).toEqual(["a", "chatty"]);
		act(() =>
			within(column("chatty"))
				.getByRole("button", { name: t("work.detail.pin") })
				.click(),
		);
		expect(useWorkViewStore.getState().pinned).toEqual(["a", "chatty"]);
		// Selecting a pinned agent marks its column; it adds none.
		act(() => useWorkViewStore.getState().select("a"));
		expect(columnKeys()).toEqual(["a", "chatty"]);
		expect(column("a").getAttribute("aria-current")).toBe("true");

		act(() =>
			within(column("chatty"))
				.getByRole("button", { name: t("work.detail.moveLeft") })
				.click(),
		);
		expect(columnKeys()).toEqual(["chatty", "a"]);
		// Drilling in a pinned column selects; the pins stay as they are.
		act(() =>
			within(
				within(column("a")).getByRole("region", {
					name: t("agents.team.label"),
				}),
			)
				.getByText("Agent b")
				.click(),
		);
		expect(useWorkViewStore.getState().pinned).toEqual(["chatty", "a"]);
		expect(columnKeys()).toEqual(["chatty", "a", "b"]);
		// Each terminal has its own surface. The Chat column uses only its lease.
		expect(
			new Set(mocks.chatSession.mock.calls.map(([agentId]) => agentId)),
		).toEqual(new Set(["chatty"]));
		expect(new Set(mocks.terminal.mock.calls.map(([props]) => props.surfaceId))).toEqual(
			new Set(["work-terminal:a", "work-terminal:b"]),
		);
	});

	it("keeps a pinned agent that was removed until the person closes it", () => {
		useWorkViewStore.setState({ pinned: ["gone", "solo"] });
		render(<WorkMain />);
		const removed = column("gone");
		expect(within(removed).getByText(t("work.detail.removed"))).toBeTruthy();
		expect(columnKeys()).toEqual(["gone", "solo"]);
		fireEvent.click(
			within(removed).getByRole("button", { name: t("work.detail.unpin") }),
		);
		expect(useWorkViewStore.getState().pinned).toEqual(["solo"]);
		expect(columnKeys()).toEqual(["solo"]);
	});
});

describe("closing a column", () => {
	/** The Work list beside the detail, as the sidebar shows it. */
	const renderWork = () =>
		render(
			<>
				<WorkList />
				<WorkMain />
			</>,
		);
	const listRow = (key: string) =>
		document.querySelector<HTMLElement>(
			`[data-slot="work-list"] [data-agent-row-key="${key}"]`,
		);
	const actionsOf = (key: string) =>
		within(
			column(key).querySelector<HTMLElement>(
				'[data-slot="work-column-actions"]',
			) as HTMLElement,
		)
			.getAllByRole("button")
			.map((button) => button.getAttribute("aria-label"));

	it("ends every column's actions with its close control", () => {
		useWorkViewStore.setState({ pinned: ["a", "solo"], selected: "chatty" });
		renderWork();
		expect(actionsOf("a")).toEqual([
			t("work.detail.moveLeft"),
			t("work.detail.moveRight"),
			t("work.detail.unpin"),
		]);
		expect(actionsOf("chatty")).toEqual([
			t("work.detail.pin"),
			t("common.close"),
		]);
	});

	it("closes the selection's column and returns focus to its list row", () => {
		useWorkViewStore.getState().select("solo");
		renderWork();
		fireEvent.click(
			within(column("solo")).getByRole("button", { name: t("common.close") }),
		);
		expect(useWorkViewStore.getState().selected).toBeNull();
		expect(columnKeys()).toEqual([]);
		expect(screen.getByText(t("work.detail.empty"))).toBeTruthy();
		expect(document.activeElement).toBe(listRow("solo"));
	});

	it("closes a pinned column by unpinning it, with no second unpin control", () => {
		useWorkViewStore.setState({ pinned: ["a"], selected: "chatty" });
		renderWork();
		const pinned = within(column("a"));
		expect(pinned.queryByRole("button", { name: t("work.detail.pin") })).toBeNull();
		expect(
			pinned.getAllByRole("button", { name: t("work.detail.unpin") }),
		).toHaveLength(1);
		fireEvent.click(pinned.getByRole("button", { name: t("work.detail.unpin") }));
		expect(useWorkViewStore.getState()).toMatchObject({
			pinned: [],
			selected: "chatty",
		});
		expect(columnKeys()).toEqual(["chatty"]);
		expect(document.activeElement).toBe(listRow("a"));
	});

	it("closes a pinned column that is also selected all the way", () => {
		useWorkViewStore.setState({ pinned: ["a", "solo"], selected: "solo" });
		renderWork();
		fireEvent.click(
			within(column("solo")).getByRole("button", {
				name: t("work.detail.unpin"),
			}),
		);
		expect(useWorkViewStore.getState()).toMatchObject({
			pinned: ["a"],
			selected: null,
		});
		expect(columnKeys()).toEqual(["a"]);
	});

	it("closes the focused column on Esc, but not while the person types in it", async () => {
		// a's row is closed, so the list draws none of the agents below it.
		useWorkViewStore.setState({
			pinned: ["a"],
			selected: "d",
			managerRowsOpen: { a: false },
		});
		renderWork();
		const conversation = within(column("d")).getByRole("region", {
			name: t("work.conversation.label"),
		});
		await within(conversation).findByText("Fix the flaky test");
		// Esc in the composer stays the composer's.
		fireEvent.keyDown(composerOf(conversation), { key: "Escape" });
		// Esc another handler already took, or with a modifier, is not a close.
		const control = within(column("a")).getByRole("button", {
			name: t("work.detail.showInSpace"),
		});
		control.addEventListener("keydown", (event) => event.preventDefault(), {
			once: true,
		});
		fireEvent.keyDown(control, { key: "Escape" });
		fireEvent.keyDown(control, { key: "Escape", shiftKey: true });
		// Esc that ends an IME composition is the composition's.
		fireEvent.keyDown(control, { key: "Escape", isComposing: true });
		expect(columnKeys()).toEqual(["a", "d"]);

		// Esc on a control in the pinned column closes that column only.
		control.focus();
		fireEvent.keyDown(control, { key: "Escape" });
		expect(useWorkViewStore.getState().pinned).toEqual([]);
		expect(columnKeys()).toEqual(["d"]);
		expect(document.activeElement).toBe(listRow("a"));

		// A click on the column's blank space focuses it, so Esc reaches it.
		const selection = column("d");
		selection.focus();
		expect(document.activeElement).toBe(selection);
		fireEvent.keyDown(selection, { key: "Escape" });
		expect(columnKeys()).toEqual([]);
		// d is folded under a's closed row.
		expect(document.activeElement).toBe(listRow("a"));
	});

	it("dismisses a keyboard-focused control's tooltip with the first Esc and closes the column with the next", async () => {
		useWorkViewStore.setState({ pinned: ["a"], selected: "d" });
		renderWork();
		const control = within(column("a")).getByRole("button", {
			name: t("work.detail.showInSpace"),
		});
		// Tab moves focus there, which opens the control's tooltip.
		fireEvent.keyDown(document.body, { key: "Tab" });
		act(() => control.focus());
		fireEvent.keyUp(document.body, { key: "Tab" });
		expect(
			await screen.findByRole("tooltip", {
				name: t("work.detail.showInSpace"),
			}),
		).toBeTruthy();

		fireEvent.keyDown(control, { key: "Escape" });
		await waitFor(() => expect(screen.queryByRole("tooltip")).toBeNull());
		expect(columnKeys()).toEqual(["a", "d"]);

		fireEvent.keyDown(control, { key: "Escape" });
		expect(columnKeys()).toEqual(["d"]);
		expect(document.activeElement).toBe(listRow("a"));
	});

	it("takes the Esc it closes on, so a maximized pane behind the Work view stays maximized", () => {
		// The pane shortcuts restore a maximized pane on an Esc still unclaimed
		// when it reaches the window.
		const atWindow = vi.fn((event: Event) =>
			isUnclaimedEscape(event as globalThis.KeyboardEvent),
		);
		window.addEventListener("keydown", atWindow);
		try {
			useWorkViewStore.getState().select("solo");
			renderWork();
			fireEvent.keyDown(
				within(column("solo")).getByRole("button", {
					name: t("work.detail.showInSpace"),
				}),
				{ key: "Escape" },
			);
		} finally {
			window.removeEventListener("keydown", atWindow);
		}
		expect(columnKeys()).toEqual([]);
		expect(atWindow).toHaveBeenCalledOnce();
		expect(atWindow).toHaveReturnedWith(false);
	});

	it("returns focus to the closed fold that holds an ended agent's row", () => {
		useAgentAttention.setState({
			displayStates: {
				...useAgentAttention.getState().displayStates,
				solo: "exited",
			},
		});
		useWorkViewStore.getState().select("solo");
		renderWork();
		const fold = listRow("solo")?.closest("details");
		expect(fold?.open).toBe(false);
		fireEvent.click(
			within(column("solo")).getByRole("button", { name: t("common.close") }),
		);
		expect(columnKeys()).toEqual([]);
		expect(document.activeElement).toBe(fold?.querySelector("summary"));
		expect(document.activeElement?.textContent).toBe(
			`${t("work.list.ended")} · 1`,
		);
	});

	it("returns focus to the nearest manager's row when the list folds the closed agent away", () => {
		// a's row is closed, so c's row is folded under it.
		useWorkViewStore.setState({
			depth: "top",
			selected: "c",
			managerRowsOpen: { a: false },
		});
		renderWork();
		expect(listRow("c")).toBeNull();
		fireEvent.keyDown(
			within(column("c")).getByRole("button", { name: t("common.close") }),
			{ key: "Escape" },
		);
		expect(columnKeys()).toEqual([]);
		expect(document.activeElement).toBe(listRow("a"));
	});
});

it("opens the current agent's pane from the conversation head only when the app knows the agent", () => {
	const app = agent("solo");
	const row: WorkRow = {
		key: "local\nsolo",
		waits: false,
		agent: {
			app,
			id: app.id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
		},
		direct: {
			key: "local\ndm",
			conversation: "dm",
			kind: "dm",
			with: [{ principal: "p", kind: "agent", agentId: app.id }],
			newest: { seq: 1, atMs: 1, author: "p", text: "Ready", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			source: { profile: "local" },
			notSent: false,
		},
	};
	const { rerender } = render(<WorkDirectConversation row={row} />);
	const open = { name: t("work.conversation.openPane") };
	fireEvent.click(screen.getByRole("button", open));
	expect(mocks.revealAgent).toHaveBeenCalledExactlyOnceWith(app.id);
	expect(screen.getByRole("button", { name: t("work.conversation.showWork") })).toBeTruthy();

	rerender(<WorkDirectConversation row={{ ...row, agent: undefined }} />);
	expect(screen.queryByRole("button", open)).toBeNull();
});

describe("the new Work screen, for an agent that never wrote to the person", () => {
	beforeEach(() => {
		if (!workPreviewOn()) turnWorkPreview();
		// d at the top level, so the list shows it.
		useStore.setState({
			agents: agents.map((each) => (each.id === "d" ? { ...each, runParent: undefined } : each)),
		});
		useWorkConversationStore.setState({ selected: "local\nd", all: false });
	});

	afterEach(() => {
		if (workPreviewOn()) turnWorkPreview();
		useWorkConversationStore.setState({ columns: [], selected: null, all: false });
	});

	it("shows the agent's work with its timeline and a place to write, not an empty page", async () => {
		render(<WorkMain />);
		const work = column("d");
		expect(work).toBeTruthy();
		const conversation = within(work).getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(await within(conversation).findByText("Fix the flaky test")).toBeTruthy();
		expect(composerOf(conversation)).toBeTruthy();
		// Its work is what shows: no second head with a way to show it.
		expect(screen.queryByRole("button", { name: t("work.conversation.showWork") })).toBeNull();
		expect(screen.queryByText(t("work.conversation.nothingYet"))).toBeNull();
	});

	it("shares the title menu pin with the agent and its Work list row", () => {
		const agy = agent("agy", { provider: "antigravity" });
		useStore.setState({ agents: [...useStore.getState().agents, agy], pinnedPanes: {} });
		useWorkConversationStore.setState({ selected: "local\nagy", all: true });
		render(
			<>
				<WorkConversationList />
				<WorkMain />
			</>,
		);
		const title = within(screen.getByRole("heading", { name: "Agent agy" })).getByRole("button");
		fireEvent.keyDown(title, { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t("workspace.pane.pin") }));
		// Its row stands under the list's Pinned heading, which is its pin there.
		const pinnedGroup = () =>
			[...document.querySelectorAll<HTMLElement>('[data-slot="work-group"]')].find(
				(group) => group.querySelector("h3")?.textContent === t("spaces.pane.pinned"),
			);
		expect(pinnedGroup()?.textContent).toContain("Agent agy");
		fireEvent.keyDown(title, { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: t("workspace.pane.unpin") }));
		expect(pinnedGroup()).toBeUndefined();
	});

	it("gives an agent whose provider shows no box here a box to write to it first (#3111)", () => {
		useStore.setState({
			agents: [...useStore.getState().agents, agent("agy", { provider: "antigravity" })],
		});
		useWorkConversationStore.setState({ selected: "local\nagy", all: false });
		render(<WorkMain />);
		expect(screen.getByText(t("work.conversation.nothingYet"))).toBeTruthy();
		expect(mocks.terminal).not.toHaveBeenCalled();
		expect(screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent agy" }))).toBeTruthy();
		// Its work is a click away, beside the conversation.
		fireEvent.click(screen.getByRole("button", { name: t("work.conversation.showWork") }));
		expect(screen.getByTestId("terminal").textContent).toBe("s-agy");
		expect(mocks.open).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(screen.queryByTestId("terminal")).toBeNull();
	});

	it("opens the right side in the one asked of those open side by side, which keeps room for it (#2651)", () => {
		useStore.setState({
			agents: [
				...useStore.getState().agents,
				agent("agy", { provider: "antigravity" }),
				agent("agz", { provider: "antigravity" }),
			],
		});
		useWorkConversationStore.setState({ columns: ["local\nagy", "local\nagz"], selected: "local\nagy", all: false });
		render(<WorkMain />);
		const showWork = { name: t("work.conversation.showWork") };
		const column = (key: string) => document.querySelector(`[data-work-column="${CSS.escape(key)}"]`);
		expect(screen.getAllByRole("button", showWork)).toHaveLength(2);
		fireEvent.click(screen.getAllByRole("button", showWork)[1]);
		// In that one alone, which the click also selects; the other still
		// offers its own and keeps its width.
		expect(screen.getAllByTestId("terminal").map((each) => each.textContent)).toEqual(["s-agz"]);
		expect(useWorkConversationStore.getState().selected).toBe("local\nagz");
		expect(screen.getAllByRole("button", showWork)).toHaveLength(1);
		expect(column("local\nagz")?.className).toContain("min-w-[45rem]");
		expect(column("local\nagy")?.className).toContain("min-w-[22.5rem]");
		act(() => useWorkSideStore.getState().close("local\nagz"));
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(column("local\nagz")?.className).toContain("min-w-[22.5rem]");
	});
});
