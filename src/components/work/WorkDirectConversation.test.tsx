// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import * as toast from "@/lib/toast";
import * as diffReview from "@/lib/ipc/diffReview";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import * as firstStart from "@/lib/sessions/launch/managedAgentFirstStart";
import * as input from "@/lib/sessions/managed/managedAgentInput";
import { ManagedAgentInputError } from "@/lib/sessions/managed/managedAgentInputError";
import * as recovery from "@/lib/sessions/managed/managedConversationRecovery";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { usePressedReplies } from "@/lib/team/suggestedReplies";
import { momentLabel } from "@/lib/ui/moment";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkPersonalTerminalStore } from "@/lib/work/workPersonalTerminalStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import {
	hmuxSessionMetadataFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { waitingReview } from "@/test/waitingReviewFixture";
import { focusByKeyboard } from "@/test/keyboardFocus";
import { letItStand } from "@/test/letItStand";
import type { Agent, Project, Space } from "@/types";

const mocks = vi.hoisted(() => ({
	read: vi.fn(),
	follow: vi.fn(),
	terminal: vi.fn(),
	open: vi.fn(),
	revealAgent: vi.fn(),
	writeText: vi.fn<(text: string) => Promise<void>>(async () => {}),
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: (text: string) => mocks.writeText(text),
}));

vi.mock("@/lib/ipc/conversations", () => ({
	readProviderConversationTranscript: (...args: unknown[]) =>
		mocks.read(...args),
	followProviderConversationTranscript: (...args: unknown[]) =>
		mocks.follow(...args),
	readAgentBackgroundWork: vi.fn().mockResolvedValue({
		items: [],
		counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 },
		truncated: false,
	}),
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: (props: { sessionId: string }) => {
		mocks.terminal(props);
		return (
			<div data-testid="terminal">
				{props.sessionId}
				<textarea data-terminal-input="" aria-label="terminal input" />
			</div>
		);
	},
}));
vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => <div>{markdown}</div>,
}));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/windows")>()),
	openAgentSessionWindow: (...args: unknown[]) => mocks.open(...args),
}));
vi.mock("@/components/work/WorkCloudOffer", () => ({
	WorkCloudOffer: ({ started }: { started: { requestId: string } }) => <p data-testid="cloud-offer">{started.requestId}</p>,
}));
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({ bringWindowForward: async () => {} }));
vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/nextUpNavigation")>()),
	revealAgent: mocks.revealAgent,
}));

import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { CornerNotice } from "@/components/common/CornerNotice";
import { openWaitingAgent } from "@/lib/agents/nextUpNavigation";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkMain } from "@/components/work/WorkMain";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { withBackend } from "@/lib/work/directConversationView";
import { conversationKey, type TeamChannelsActions, type TeamMessage, type TeamOutcome } from "@/lib/team/teamModel";

function agent(id: string, patch: Partial<Agent> = {}) {
	return managedAgentFixture({
		id,
		name: id,
		displayName: `Agent ${id}`,
		provider: "codex",
		projectId: "p-app",
		sessionId: `s-${id}`,
		runtimeBinding: managedBindingFixture({ sessionId: `s-${id}` }),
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

function recordedAgent(provider: Agent["provider"]) {
	return agent("d", {
		provider,
		runtimeBinding: managedBindingFixture({
			sessionId: "s-d",
			conversationIdentity: { ...conversationIdentity, providerId: provider },
		}),
	});
}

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

const composerOf = (scope: HTMLElement) =>
	within(scope).getByRole("textbox", {
		name: t("agents.chat.composerLabel"),
	}) as HTMLTextAreaElement;

beforeEach(() => {
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
		function (this: HTMLElement) {
			return this.hasAttribute("data-index") ? 32 : 600;
		},
	);
	useStore.setState({
		agents: [recordedAgent("codex"), agent("solo")],
		activeSpaceId: "space-a",
		spaces: [{ id: "space-a", name: "Main" }] as Space[],
		layouts: {},
		projects: [
			{ id: "p-app", name: "app", path: "/app", kind: "local", isRepo: true },
		] as Project[],
		hmuxSessionMetadata: {},
		sessionActivity: {},
		sessionAgentRuntimeState: { "s-d": idleRuntime },
		sessionAgentRuntimeObservers: {},
		chatDrafts: {},
	});
	useAgentAttention.setState({
		...useAgentAttention.getInitialState(),
		displayStates: { d: "waiting", solo: "waiting" },
	});
	useWindowSidebarStore.getState().setTab("work");
	useWorkConversationStore.setState({ columns: [], selected: null, opening: null, answerAsked: null, all: false });
	useWorkNewStore.setState({ started: null });
	useWorkSideStore.setState({ byRow: new Map(), columnTerminals: new Map() });
	mocks.read.mockReset().mockResolvedValue(transcript);
	mocks.follow.mockReset().mockResolvedValue(() => {});
	mocks.terminal.mockReset();
	mocks.open.mockReset();
	mocks.revealAgent.mockReset();
	mocks.writeText.mockReset().mockResolvedValue(undefined);
});

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	useWorkConversationStore.setState({ columns: [], selected: null, opening: null, answerAsked: null, all: false });
	useWorkNewStore.setState({ started: null });
	useWorkSideStore.setState({ byRow: new Map() });
});

function directRow(app: Agent): WorkRow {
	return {
		key: `local\n${app.id}`,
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
}

/** The source of the person's one direct conversation with `app`, whose
 * one message takes `patch`. */
function directSource(app: Agent, convId: string, patch: Partial<TeamMessage> = {}) {
	const orgId = "org-test";
	const convKey = conversationKey(orgId, convId);
	return {
		snapshot: {
			organizations: [
				{
					id: orgId,
					name: "Personal",
					personal: true,
					granted: ["organization.read"],
				},
			],
			organizationMembers: new Map([[orgId, ["prn-me", "prn-d"]]]),
			viewer: "prn-me",
			directory: new Map([
				[
					"prn-me",
					{ kind: "person" as const, id: "prn-me", name: "Me", handle: "me" },
				],
				[
					"prn-d",
					{
						kind: "agent" as const,
						id: "prn-d",
						owner: "prn-me",
						name: app.displayName ?? app.name,
						handle: app.name,
						agentId: app.id,
					},
				],
			]),
			conversations: new Map([
				[
					orgId,
					[
						{
							key: convKey,
							conversation: {
								id: convId,
								kind: "dm" as const,
								visibility: "private" as const,
								name: app.displayName ?? app.name,
								parties: ["prn-me", "prn-d"],
								lastSeq: 1,
							},
							granted: ["conversation.read", "message.post"],
							unread: 0,
							mentions: 0,
							lastReadSeq: 1,
						},
					],
				],
			]),
			messages: new Map([
				[
					convKey,
					[
						{
							id: "m-1",
							conversation: convId,
							seq: 1,
							author: "prn-d",
							createdAtMs: 1000,
							body: "Ready",
							...patch,
							mentions: [],
							clientId: "c-1",
							replies: 0,
							verified: "agent" as const,
							reactions: [],
						},
					],
				],
			]),
			milestones: new Map(),
			members: new Map([[convKey, ["prn-me", "prn-d"]]]),
			unsent: new Map(),
			refused: new Map(),
		},
		actions: {
			show: () => () => {},
			markRead: vi.fn(async () => ({ taken: true as const })),
		},
	} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
}

describe("finding questions in Work", () => {
	const key = conversationKey("org-test", "dm");

	function setup() {
		const app = agent("solo");
		const source = directSource(app, "dm")!;
		const row = directRow(app);
		const message = source.snapshot.messages.get(key)![0];
		const question: TeamMessage = { ...message, body: "Which **machine**?", ask: { state: "open" } };
		const latest: TeamMessage = { ...message, id: "m-3", seq: 3, body: "The build passed." };
		let finish!: () => void;
		const showEarlier = vi.fn<TeamChannelsActions["showEarlier"]>(() =>
			new Promise((resolve) => { finish = () => resolve({ taken: true, came: true }); }),
		);
		const actions = { ...source.actions, showEarlier };
		const view = (messages: TeamMessage[], asking: number, earlier = false) => (
			<TeamChannelsProvider source={{
				actions,
				snapshot: { ...source.snapshot, messages: new Map([[key, messages]]), earlier: new Set(earlier ? [key] : []) },
			}}>
				<WorkDirectConversation row={{ ...row, direct: { ...row.direct!, asking } }} />
			</TeamChannelsProvider>
		);
		return { view, question, latest, showEarlier, settle: () => act(async () => finish()) };
	}

	it("jumps to the original question under a newer report only when asked, and clears after an answer", async () => {
		const { view, question, latest } = setup();
		const shown = render(view([question, latest], 1));
		const jump = screen.getByRole("button", { name: t("work.questions.go") });
		expect(document.querySelector("[data-highlighted=true]")).toBeNull();
		fireEvent.click(jump);
		await waitFor(() => expect(document.querySelector("[data-highlighted=true]")?.textContent).toContain("machine"));
		shown.rerender(view([{ ...question, ask: { state: "answered" } }, latest], 0));
		expect(screen.queryByRole("button", { name: t("work.questions.go") })).toBeNull();
	});

	it("reads earlier pages only on demand and jumps once the missing question arrives", async () => {
		const { view, question, latest, showEarlier, settle } = setup();
		const shown = render(view([latest], 1, true));
		expect(showEarlier).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("work.questions.go") }));
		await waitFor(() => expect(showEarlier).toHaveBeenCalledWith(key));
		const between = { ...latest, id: "m-2", seq: 2, body: "Still building." };
		shown.rerender(view([between, latest], 1, true));
		// The store publishes the page before it releases the in-flight read.
		expect(showEarlier).toHaveBeenCalledTimes(1);
		await settle();
		await waitFor(() => expect(showEarlier).toHaveBeenCalledTimes(2));
		expect(document.querySelector("[data-highlighted=true]")).toBeNull();
		shown.rerender(view([question, between, latest], 1));
		await settle();
		await waitFor(() => expect(document.querySelector("[data-highlighted=true]")?.textContent).toContain("machine"));
		expect(showEarlier).toHaveBeenCalledTimes(2);
	});

	it("stops reading if the question closes or the reader leaves while a page is in flight", async () => {
		const { view, latest, showEarlier, settle } = setup();
		const shown = render(view([latest], 1, true));
		fireEvent.click(screen.getByRole("button", { name: t("work.questions.go") }));
		shown.rerender(view([latest], 0, true));
		await settle();
		expect(showEarlier).toHaveBeenCalledTimes(1);
		expect(document.querySelector("[data-highlighted=true]")).toBeNull();
	});

	it.each(["go", "all"] as const)("reports a missing card when the last page arrives for %s", async (choice) => {
		const { view, latest, settle } = setup();
		const notice = vi.spyOn(toast, "showToast").mockReturnValue(0);
		const shown = render(view([latest], 2, true));
		const control = screen.getByRole("button", { name: t(choice === "go" ? "work.questions.go" : "work.questions.all") });
		if (choice === "go") fireEvent.click(control);
		else fireEvent.keyDown(control, { key: "Enter" });
		expect(notice).not.toHaveBeenCalled();
		shown.rerender(view([{ ...latest, id: "m-1", seq: 1, deletedAtMs: 10, body: "" }, latest], 2));
		await settle();
		expect(notice).toHaveBeenCalledExactlyOnceWith(t("team.message.notHere"));
		expect(document.querySelector("[data-highlighted=true]")).toBeNull();
	});

	it("offers open questions oldest first and takes a choice to its own card", async () => {
		const { view, question, latest } = setup();
		const second = { ...question, id: "m-2", seq: 2, body: "Which date?\nExtra detail." };
		render(view([question, second, latest], 2));
		const strip = document.querySelector("[data-slot=work-open-questions]");
		expect(strip?.textContent).toContain("Which machine?");
		fireEvent.keyDown(screen.getByRole("button", { name: t("work.questions.all") }), { key: "Enter" });
		const items = await screen.findAllByRole("menuitem");
		expect(items.map((item) => item.querySelector("span")?.textContent)).toEqual(["Which machine?", "Which date?"]);
		expect(items.every((item) => item.querySelector("time"))).toBe(true);
		fireEvent.click(items[1]);
		await waitFor(() => expect(document.querySelector("[data-highlighted=true]")?.textContent).toContain("Which date?"));
	});

	it("moves the preview without scrolling on a remote answer and hides it on withdrawal", () => {
		const { view, question, latest } = setup();
		const second = { ...question, id: "m-2", seq: 2, body: "Which date?" };
		const shown = render(view([question, second, latest], 2));
		const answered = { ...question, ask: { state: "answered" as const } };
		shown.rerender(view([answered, second, latest], 1));
		expect(document.querySelector("[data-slot=work-open-questions]")?.textContent).toContain("Which date?");
		expect(document.querySelector("[data-highlighted=true]")).toBeNull();
		shown.rerender(view([answered, { ...second, ask: { state: "withdrawn" } }, latest], 0));
		expect(document.querySelector("[data-slot=work-open-questions]")).toBeNull();
	});

	it("leaves the latest question on its own and keeps private cards out of previews", () => {
		const { view, question, latest } = setup();
		const shown = render(view([question], 1));
		expect(document.querySelector("[data-slot=work-open-questions]")).toBeNull();
		shown.rerender(view([{ ...question, ask: { state: "open", response: { kind: "secretElsewhere" } } }, latest], 1));
		const strip = document.querySelector("[data-slot=work-open-questions]");
		expect(strip?.textContent).toContain(t("team.secret.value"));
		expect(strip?.textContent).not.toContain("machine");
	});
});

describe("suggested replies in Work", () => {
	const key = conversationKey("org-test", "dm");
	const place = draftPlace(key);
	const group = () => screen.queryByRole("group", { name: t("team.message.suggestedReplies") });
	const box = () => screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent solo" }));
	const choices = ["Here", "Over there"];
	const draft = () => draftAt(useComposerDrafts.getState(), place);

	afterEach(() => {
		useComposerDrafts.setState(useComposerDrafts.getInitialState());
		usePressedReplies.setState(usePressedReplies.getInitialState());
	});

	function show() {
		const app = agent("solo");
		const source = directSource(app, "dm", { body: "Where?\n1. Here\n2. Over there", choices })!;
		const snapshot = withBackend(source.snapshot, { answers: true });
		let finish!: (result: TeamOutcome) => void;
		const post = vi.fn<TeamChannelsActions["post"]>(() => new Promise<TeamOutcome>((resolve) => { finish = resolve; }));
		const actions = { ...source.actions, post };
		const view = (state = snapshot) => (
			<TeamChannelsProvider source={{ snapshot: state, actions }}>
				<WorkDirectConversation row={directRow(app)} />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view());
		return {
			post,
			leaveAndReturn: () => {
				cleanup();
				render(view());
			},
			finish: (result: TeamOutcome) => act(async () => finish(result)),
			offer: (next: string[]) => rerender(view({
				...snapshot,
				messages: new Map([[key, snapshot.messages.get(key)!.map((message) => ({ ...message, choices: next }))]]),
			})),
			kept: () => rerender(view({
				...snapshot, unsent: new Map([[key, [{ change: "post", message: "kept", body: choices[0] }]]]),
			})),
		};
	}

	it("takes no press on choices that are new or have just changed", async () => {
		const send = show();
		const press = (name: string) => {
			fireEvent.pointerDown(screen.getByRole("button", { name }));
			fireEvent.click(screen.getByRole("button", { name }), { detail: 1 });
		};
		await screen.findByRole("button", { name: choices[0] });
		press(choices[0]);
		await letItStand();
		// A press that began on the old choices doesn't send one of the new.
		fireEvent.pointerDown(screen.getByRole("button", { name: choices[0] }));
		send.offer(["Delete it", "Keep it"]);
		fireEvent.click(screen.getByRole("button", { name: "Delete it" }), { detail: 1 });
		press("Delete it");
		// They look the same while they wait.
		expect(screen.getByRole("button", { name: "Delete it" })).toHaveProperty("disabled", false);
		expect(send.post).not.toHaveBeenCalled();
		await letItStand();
		press("Keep it");
		expect(send.post).toHaveBeenCalledExactlyOnceWith(key, { body: "Keep it", answers: 1, mentions: [], files: [] });
	});

	it("posts the label once as a reply and returns focus without changing the draft or its files", async () => {
		useComposerDrafts.getState().change(place, () => ({
			body: "Still writing", answers: { seq: 1 },
			files: [{ fileName: "note.txt", mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" }],
		}));
		const before = draft();
		const send = show();
		const replies = await screen.findByRole("group", { name: t("team.message.suggestedReplies") });
		expect(document.querySelector("[data-slot=team-ask]")).toBeNull();
		expect(screen.getByText("Where?")).toBeTruthy();
		const buttons = within(replies).getAllByRole("button");
		expect(buttons.map((button) => button.textContent)).toEqual(choices);
		expect(replies.contains(document.activeElement)).toBe(false);
		await letItStand();
		buttons[1].focus();
		fireEvent.click(buttons[1]);
		expect(document.activeElement).toBe(box());
		for (const button of buttons) expect(button).toHaveProperty("disabled", true);
		fireEvent.click(buttons[0]);
		expect(send.post).toHaveBeenCalledExactlyOnceWith(key, { body: choices[1], answers: 1, mentions: [], files: [] });
		await send.finish({ taken: true });
		expect(group()).toBeNull();
		expect(document.activeElement).toBe(box());
		expect(draft()).toBe(before);
	});

	it("sends a reply once when the conversation is left and opened again before the host answers", async () => {
		const send = show();
		const button = await screen.findByRole("button", { name: choices[1] });
		await letItStand();
		fireEvent.click(button);
		send.leaveAndReturn();
		const again = await screen.findByRole("button", { name: choices[1] });
		expect(again).toHaveProperty("disabled", true);
		fireEvent.click(again);
		expect(send.post).toHaveBeenCalledOnce();
		await send.finish({ taken: true });
		expect(group()).toBeNull();
		send.leaveAndReturn();
		await screen.findByText("Where?");
		expect(group()).toBeNull();
	});

	it("allows another choice after refusal and leaves a kept reply to the usual unsent list", async () => {
		const send = show();
		const button = await screen.findByRole("button", { name: choices[1] });
		await letItStand();
		fireEvent.click(button);
		await send.finish({ taken: false, notice: { reason: "denied" } });
		expect(screen.getByText(t("team.notice.denied"))).toBeTruthy();
		const again = screen.getByRole("button", { name: choices[0] });
		expect(again).toHaveProperty("disabled", false);
		fireEvent.click(again);
		expect(screen.queryByText(t("team.notice.denied"))).toBeNull();
		await send.finish({ taken: false, notice: { reason: "not_sent" } });
		expect(group()).toBeNull();
		send.kept();
		expect(screen.getByText(t("team.unsent.post"))).toBeTruthy();
		expect(document.querySelector("[data-slot=team-unsent]")?.textContent).toContain(choices[0]);
		expect(group()).toBeNull();
	});

	it("withdraws the offer while a typed post goes out and until the timeline catches up", async () => {
		const send = show();
		await screen.findByRole("button", { name: choices[1] });
		fireEvent.change(box(), { target: { value: "Somewhere else" } });
		fireEvent.keyDown(box(), { key: "Enter" });
		expect(group()).toBeNull();
		// A file arriving while the post goes out stays in the box.
		const later = { fileName: "later.txt", mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" };
		act(() => useComposerDrafts.getState().change(place, () => ({ files: [later] })));
		await send.finish({ taken: true });
		expect(draft().files).toEqual([later]);
		expect(group()).toBeNull();
	});
});

describe("writing to an agent over the app's SSH connection (#5113)", () => {
	const remote = agent("solo", {
		sessionKind: "ssh",
		runtimeBinding: {
			schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: "server",
			sessionId: "s-solo", workspaceId: "workspace", createIdempotencyKey: "create", commandBridgeNonce: "nonce",
		},
	});
	const row = { ...directRow(remote), direct: undefined };
	const box = () => screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent solo" })) as HTMLTextAreaElement;
	const send = () => fireEvent.click(screen.getByRole("button", { name: t("agents.chat.send") }));
	const receipt = { terminalEpoch: "epoch" };
	const pendingWrite = () => {
		let confirm!: () => void;
		const submit = vi.spyOn(input, "sendHmuxAgentCommandInput").mockImplementation(
			() => new Promise((resolve) => { confirm = () => resolve(receipt); }),
		);
		return { submit, confirm: () => act(async () => confirm()) };
	};

	beforeEach(() => {
		useStore.setState({ agents: [remote] });
		vi.spyOn(directConversations(), "openWith").mockResolvedValue({ refused: { reason: "home.unknown_agent" } });
	});
	afterEach(() => useComposerDrafts.setState(useComposerDrafts.getInitialState()));

	it("submits once to the SSH terminal and clears the box only after the write", async () => {
		const { submit, confirm } = pendingWrite();
		render(<WorkDirectConversation row={row} />);
		fireEvent.change(box(), { target: { value: "Check the build" } });
		send();
		send();
		expect(submit).toHaveBeenCalledExactlyOnceWith(remote, "Check the build", true, 0);
		expect(directConversations().openWith).not.toHaveBeenCalled();
		expect(box().value).toBe("Check the build");
		expect(box().readOnly).toBe(true);
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(screen.getByText(t("work.conversation.inTerminal"))).toBeTruthy();
		expect(screen.queryByText(t("work.conversation.nothingYet"))).toBeNull();
		expect(useAgentAttention.getState().armedCompletions).toEqual({});
		await confirm();
		expect(useAgentAttention.getState().armedCompletions).toEqual({ [remote.sessionId]: true });
		expect(box().value).toBe("");
		const terminal = screen.getByTestId("terminal");
		expect(terminal.textContent).toBe(remote.sessionId);
		expect(screen.getByRole("complementary").contains(terminal)).toBe(true);

		box().focus();
		fireEvent.change(box(), { target: { value: "And the logs" } });
		await act(async () => { fireEvent.keyDown(box(), { key: "Enter" }); });
		expect(submit).toHaveBeenCalledTimes(2);
		await confirm();
		expect(box().value).toBe("");
		expect(screen.getByTestId("terminal")).toBe(terminal);
		expect(document.activeElement).toBe(box());
	});

	it("keeps Korean text one byte over the terminal limit and explains why it was not sent", async () => {
		const submit = vi.spyOn(input, "sendHmuxAgentCommandInput").mockResolvedValue(receipt);
		render(<WorkDirectConversation row={row} />);
		// Each syllable takes three UTF-8 bytes. Enter is one more byte.
		const body = "한".repeat(input.MAX_MANAGED_AGENT_INPUT_BYTES / 3);
		fireEvent.change(box(), { target: { value: body } });
		await act(async () => { send(); });
		expect(submit).toHaveBeenCalledTimes(0);
		expect(directConversations().openWith).not.toHaveBeenCalled();
		expect(box().value).toBe(body);
		expect(box().readOnly).toBe(false);
		expect(screen.getByText(t("work.conversation.terminalTooLong"))).toBeTruthy();
		expect(screen.queryByTestId("terminal")).toBeNull();
	});

	it("leaves a different conversation alone when the terminal confirms a write", async () => {
		const { submit, confirm } = pendingWrite();
		const other = agent("other", { provider: "gemini" });
		useStore.setState({ agents: [remote, other] });
		const view = render(<WorkDirectConversation row={row} />);
		fireEvent.change(box(), { target: { value: "First" } });
		send();
		view.rerender(<WorkDirectConversation row={{ ...directRow(other), direct: undefined }} />);
		const next = screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent other" }));
		fireEvent.change(next, { target: { value: "Second" } });
		await confirm();
		expect(screen.getByDisplayValue("Second")).toBe(next);
		expect(screen.queryByTestId("terminal")).toBeNull();
		view.rerender(<WorkDirectConversation row={row} />);
		expect(box().value).toBe("");
		expect(submit).toHaveBeenCalledExactlyOnceWith(remote, "First", true, 0);
	});

	it("keeps an unconfirmed draft with a warning across a remount without resending", async () => {
		const submit = vi.spyOn(input, "sendHmuxAgentCommandInput").mockRejectedValue(new Error("lost reply"));
		const view = render(<WorkDirectConversation row={row} />);
		fireEvent.change(box(), { target: { value: "Hello" } });
		await act(async () => { send(); });
		view.unmount();
		render(<WorkDirectConversation row={row} />);
		expect(box().value).toBe("Hello");
		expect(screen.getByText(t("work.conversation.terminalUnconfirmed"))).toBeTruthy();
		expect(submit).toHaveBeenCalledOnce();
		expect(directConversations().openWith).not.toHaveBeenCalled();
	});

	it("keeps a refused message with the reason and lets the person send again", async () => {
		const error = new ManagedAgentInputError("hmux_input_draft_pending", "held");
		error.deliveryState = "not_written";
		const submit = vi.spyOn(input, "sendHmuxAgentCommandInput").mockRejectedValueOnce(error).mockResolvedValue(receipt);
		render(<WorkDirectConversation row={row} />);
		fireEvent.change(box(), { target: { value: "Check the build" } });
		await act(async () => { send(); });
		expect(submit).toHaveBeenCalledExactlyOnceWith(remote, "Check the build", true, 0);
		expect(useAgentAttention.getState().armedCompletions).toEqual({});
		expect(box().value).toBe("Check the build");
		expect(screen.getByText(t("agents.nativeChat.error.terminalDraft"))).toBeTruthy();
		await act(async () => { send(); });
		expect(submit).toHaveBeenCalledTimes(2);
		expect(useAgentAttention.getState().armedCompletions).toEqual({ [remote.sessionId]: true });
		expect(box().value).toBe("");
	});

	it.each([
		["an approval", "blocked"],
		["a question", "input"],
	] as const)("keeps the message instead of submitting Enter to %s", async (_, state) => {
		const submit = vi.spyOn(input, "sendHmuxAgentCommandInput").mockResolvedValue(receipt);
		useAgentAttention.setState({ displayStates: { [remote.id]: state } });
		render(<WorkDirectConversation row={row} />);
		fireEvent.change(box(), { target: { value: "Check the build" } });
		await act(async () => { send(); });
		expect(submit).not.toHaveBeenCalled();
		expect(directConversations().openWith).not.toHaveBeenCalled();
		expect(box().value).toBe("Check the build");
		expect(box().readOnly).toBe(false);
		expect(screen.getByText(t("agents.nativeChat.error.attentionPending"))).toBeTruthy();
		expect(useAgentAttention.getState().armedCompletions).toEqual({});
	});

	it("keeps the terminal draft and explains when the ended conversation is unknown", async () => {
		useAgentAttention.setState({ displayStates: { solo: "exited" } });
		render(<WorkDirectConversation row={row} />);
		expect(screen.getByText(t("work.conversation.inTerminal"))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("work.conversation.openTerminal") })).toBeNull();
		fireEvent.change(box(), { target: { value: "One more thing" } });
		await act(async () => { send(); });
		expect(screen.getByText(t("agents.update.state.conversationUnknown"))).toBeTruthy();
		expect(box().value).toBe("One more thing");
		expect(directConversations().openWith).not.toHaveBeenCalled();
	});
});

describe("the terminal the agent runs in (#4106)", () => {
	const openTerminal = { name: t("work.conversation.openTerminal") };
	const openShell = { name: t("work.side.terminal.open") };
	const titleMenu = () =>
		fireEvent.keyDown(within(screen.getByRole("heading", { level: 1 })).getByRole("button"), { key: "Enter" });

	it("shows beside the conversation, without a pane, a window or a shell", () => {
		const app = agent("solo", { worktreePath: "/app" });
		const row = directRow(app);
		render(<WorkDirectConversation row={row} />);
		fireEvent.click(screen.getByRole("button", openTerminal));
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(within(aside).getByTestId("terminal").textContent).toBe("s-solo");
		expect(useWorkPersonalTerminalStore.getState().creating.size).toBe(0);
		expect(mocks.revealAgent).not.toHaveBeenCalled();
		expect(mocks.open).not.toHaveBeenCalled();
		// The shell is the second choice, under its own name.
		titleMenu();
		expect(screen.getByRole("menuitem", openTerminal)).toBeTruthy();
		expect(screen.getByRole("menuitem", openShell)).toBeTruthy();
	});

	it("is a pressed button while it shows, and a second press puts the side back as it was", () => {
		const app = agent("solo", { worktreePath: "/app" });
		const row = directRow(app);
		render(<WorkDirectConversation row={row} />);
		const button = screen.getByRole("button", openTerminal);
		const side = () => screen.queryByRole("complementary", { name: t("work.side.label") });
		const about = t("work.side.tab.about");
		expect(button.getAttribute("aria-pressed")).toBe("false");
		fireEvent.click(button);
		expect(button.getAttribute("aria-pressed")).toBe("true");
		fireEvent.click(button);
		expect(side()).toBeNull();
		expect(button.getAttribute("aria-pressed")).toBe("false");

		act(() => useWorkSideStore.getState().openTab(row.key, "about"));
		fireEvent.click(button);
		expect(screen.getByTestId("terminal")).toBeTruthy();
		// Behind another tab it doesn't show, so the button opens it again.
		fireEvent.click(within(side()!).getByRole("tab", { name: about }));
		expect(button.getAttribute("aria-pressed")).toBe("false");
		fireEvent.click(button);
		expect(button.getAttribute("aria-pressed")).toBe("true");
		fireEvent.click(button);
		expect(within(side()!).getByRole("tab", { name: about }).getAttribute("aria-selected")).toBe("true");
		expect(screen.queryByTestId("terminal")).toBeNull();
	});

	it("takes the place of the agent's own work and gives it back, never drawn twice", async () => {
		useWorkConversationStore.setState({ selected: "local\nd", all: false });
		render(<WorkMain />);
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", openTerminal));
		expect(screen.getAllByTestId("terminal").map((each) => each.textContent)).toEqual(["s-d"]);
		expect(screen.queryByRole("complementary", { name: t("work.side.label") })).toBeNull();
		expect(screen.queryByRole("button", openTerminal)).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("agents.nativeChat.conversation") }));
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
	});

	it("is not offered for a Chat agent, whose button names the shell", () => {
		const app = agent("chat", {
			provider: "claude",
			worktreePath: "/app",
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-a",
			},
		});
		render(<WorkDirectConversation row={directRow(app)} />);
		expect(screen.queryByRole("button", openTerminal)).toBeNull();
		expect(screen.getByRole("button", openShell).textContent).toBe(t("work.side.terminal.open"));
		titleMenu();
		expect(screen.queryByRole("menuitem", openTerminal)).toBeNull();
	});

	it("says when the compacting agent will read a message waiting on its step", async () => {
		useAgentAttention.setState({ displayStates: { solo: "working" } });
		const app = agent("solo");
		useStore.setState({
			agents: [app],
			sessionAgentRuntimeState: { "s-solo": {
				terminalEpoch: "epoch", revision: "1", observedThroughOutputSeq: "1", lifecycle: "running",
				activity: "working", attention: "none", source: "provider_event", compactingSinceUnixMs: Date.now(),
			} },
			sessionAgentRuntimeObservers: { "s-solo": { stream: "epoch" } },
		});
		const source = directSource(app, "dm", { author: "prn-me", notDelivered: [{ agent: "prn-d", reason: "agent.step" }] });
		render(<TeamChannelsProvider source={source}><WorkDirectConversation row={directRow(app)} /></TeamChannelsProvider>);
		expect(await screen.findByText(t("team.notDelivered.compacting", { agent: "Agent solo" }))).toBeTruthy();
		act(() => useStore.setState({ agents: [{ ...app, displayName: "Release walkthrough" }] }));
		expect(screen.getByText(t("team.notDelivered.compacting", { agent: "Release walkthrough" }))).toBeTruthy();
	});

	it("opens for a resting agent's untaken message and stays off a message waiting on a step", async () => {
		const app = agent("solo", { worktreePath: "/app" });
		const source = directSource(app, "dm", {
			author: "prn-me",
			notDelivered: [{ agent: "prn-d", reason: "delivery.waiting" }],
		});
		const { unmount } = render(
			<TeamChannelsProvider source={source}>
				<WorkDirectConversation row={directRow(app)} />
			</TeamChannelsProvider>,
		);
		const line = (await screen.findByText(t("team.notDelivered.waiting", { agent: "Agent solo" }))).closest("li")!;
		fireEvent.click(within(line).getByRole("button", openTerminal));
		expect(screen.getByTestId("terminal").textContent).toBe("s-solo");
		unmount();

		const stepSource = directSource(app, "dm", {
			author: "prn-me",
			notDelivered: [{ agent: "prn-d", reason: "agent.step" }],
		});
		render(
			<TeamChannelsProvider source={stepSource}>
				<WorkDirectConversation row={directRow(app)} />
			</TeamChannelsProvider>,
		);
		const stepLine = (await screen.findByText(t("team.notDelivered.agentStep", { agent: "Agent solo" }))).closest("li")!;
		expect(within(stepLine).queryByRole("button", openTerminal)).toBeNull();
	});

	it("names Antigravity's limit menu and reset time on the Work line, keeping Open terminal (#5049)", async () => {
		const app = agent("solo", { provider: "antigravity", worktreePath: "/app" });
		const resetAt = Date.now() + 30 * 60_000;
		const withReset = directSource(app, "dm", {
			author: "prn-me",
			notDelivered: [{ agent: "prn-d", reason: "delivery.limit_menu", untilMs: resetAt }],
		});
		const { unmount } = render(
			<TeamChannelsProvider source={withReset}>
				<WorkDirectConversation row={directRow(app)} />
			</TeamChannelsProvider>,
		);
		const expected = t("team.notDelivered.limitMenuWithReset", {
			time: momentLabel(resetAt, Date.now()),
		});
		const line = (await screen.findByText(expected)).closest("li")!;
		expect(line.textContent).not.toContain(
			t("team.notDelivered.until", { time: momentLabel(resetAt, Date.now()) }),
		);
		expect(within(line).getByRole("button", openTerminal)).toBeTruthy();
		unmount();

		const withoutReset = directSource(app, "dm", {
			author: "prn-me",
			notDelivered: [{ agent: "prn-d", reason: "delivery.limit_menu" }],
		});
		render(
			<TeamChannelsProvider source={withoutReset}>
				<WorkDirectConversation row={directRow(app)} />
			</TeamChannelsProvider>,
		);
		const plainLine = (await screen.findByText(t("team.notDelivered.limitMenu"))).closest("li")!;
		expect(within(plainLine).getByRole("button", openTerminal)).toBeTruthy();
	});

	it("takes the keyboard once, and leaves the agent's pane on the view it had", () => {
		const app = agent("solo", { worktreePath: "/app", nativeView: "conversation" });
		useStore.setState({ agents: [app] });
		render(<WorkDirectConversation row={directRow(app)} />);
		fireEvent.click(screen.getByRole("button", openTerminal));
		const input = () => screen.getByRole("textbox", { name: "terminal input" });
		expect(document.activeElement).toBe(input());
		fireEvent.click(
			within(screen.getByRole("complementary", { name: t("work.side.label") })).getByRole("tab", {
				name: t("work.side.tab.about"),
			}),
		);
		const work = screen.getByRole("tab", { name: t("work.side.tab.work") });
		work.focus();
		fireEvent.click(work);
		expect(input()).toBeTruthy();
		expect(document.activeElement).toBe(work);
		expect(useStore.getState().agents[0].nativeView).toBe("conversation");
		// Put away and asked for again, it takes the keyboard again.
		fireEvent.click(screen.getByRole("button", openTerminal));
		expect(screen.queryByTestId("terminal")).toBeNull();
		fireEvent.click(screen.getByRole("button", openTerminal));
		expect(document.activeElement).toBe(input());
	});

	it("leaves an approval's one card in the side panel once that is back on its conversation", async () => {
		const [app] = useStore.getState().agents;
		render(
			<TeamChannelsProvider source={directSource(app, "dm")}>
				<WorkDirectConversation row={directRow(app)} />
			</TeamChannelsProvider>,
		);
		fireEvent.click(screen.getByRole("button", openTerminal));
		fireEvent.keyDown(screen.getByRole("button", { name: t("agents.runtime.viewLabel") }), { key: "Enter" });
		fireEvent.click(await screen.findByRole("menuitemradio", { name: t("agents.nativeChat.conversation") }));
		await waitFor(() => expect(screen.queryByTestId("terminal")).toBeNull());
		act(() =>
			useStore.setState({
				sessionAgentRuntimeState: {
					"s-d": {
						...idleRuntime,
						attention: "approval_required",
						attentionId: "att-1",
						approvalRequest: {
							toolName: "Bash",
							summary: "pnpm test",
							choices: ["approve", "deny"],
							dialogName: "approve Bash",
						},
					},
				},
			}),
		);
		act(() => useAgentAttention.setState({ displayStates: { d: "blocked" } }));
		expect(await screen.findAllByRole("button", { name: t("agents.chat.allow") })).toHaveLength(1);
	});

	it("only takes the keyboard where the column shows the terminal already", async () => {
		mocks.read.mockResolvedValue({ ...transcript, finalResponse: null, entries: [] });
		useWorkConversationStore.setState({ selected: "local\nd", all: false });
		render(<WorkMain />);
		const terminal = await screen.findByTestId("terminal");
		fireEvent.click(screen.getByRole("button", openTerminal));
		expect(screen.getByTestId("terminal")).toBe(terminal);
		expect(document.activeElement).toBe(within(terminal).getByRole("textbox"));
		expect(screen.queryByRole("button", { name: t("agents.nativeChat.conversation") })).toBeNull();
	});

	describe("opened for an agent that waits on it (#4173)", () => {
		const terminalOnly: HmuxAgentRuntimeState = {
			...idleRuntime,
			attention: "approval_required",
			attentionId: "att-1",
			approvalRequest: { toolName: "Bash", summary: "pnpm test", choices: [] },
		};
		const reads = (runtime?: HmuxAgentRuntimeState) =>
			useStore.setState({ sessionAgentRuntimeState: runtime ? { "s-d": runtime } : {} });
		const ask = (runtime?: HmuxAgentRuntimeState) =>
			act(async () => {
				reads(runtime);
				expect(openWaitingAgent("d")).toBe(true);
			});
		const input = () => screen.getByRole("textbox", { name: "terminal input" });

		it("comes up in Work with the keyboard, in place of the work of an agent that never wrote", async () => {
			useWindowSidebarStore.getState().setTab("spaces");
			useWorkConversationStore.setState({ selected: "local\nsolo" });
			render(<WorkMain />);
			await ask(terminalOnly);
			await waitFor(() => expect(document.activeElement).toBe(input()));
			expect(screen.getByTestId("terminal").textContent).toBe("s-d");
			expect(useWindowSidebarStore.getState().tab).toBe("work");
			expect(mocks.revealAgent).not.toHaveBeenCalled();
			expect(useWorkConversationStore.getState().answerAsked).toBeNull();
		});

		it("keeps the corner above a request between the messages and the composer", async () => {
			const [app] = useStore.getState().agents;
			reads(terminalOnly);
			vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
				if (this.closest(".fixed")) {
					const lift = Number.parseFloat(this.style.marginBottom || "0");
					return DOMRect.fromRect({ x: 600, y: 600 - lift, width: 380, height: 180 });
				}
				const asks = '[data-slot="work-agent-asks"]';
				const top = this.matches(asks) || this.querySelector(asks) ? 550 : 700;
				return DOMRect.fromRect({ y: top, width: 1000, height: 800 - top });
			});
			render(
				<TeamChannelsProvider source={directSource(app, "dm")}>
					<WorkDirectConversation row={directRow(app)} />
					<CornerNotice><p>Corner</p></CornerNotice>
				</TeamChannelsProvider>,
			);
			const request = await screen.findByText(t("agents.nativeChat.approval.inTerminal"));
			const corner = screen.getByText("Corner").parentElement!;
			const card = request.closest('[data-slot="work-agent-asks"]')!;
			expect(corner.getBoundingClientRect().bottom).toBeLessThan(card.getBoundingClientRect().top);
		});

		it("comes up beside its conversation, each time it is asked for", async () => {
			const [app] = useStore.getState().agents;
			render(
				<TeamChannelsProvider source={directSource(app, "dm")}>
					<WorkDirectConversation row={directRow(app)} />
				</TeamChannelsProvider>,
			);
			const card = async () => {
				const text = await screen.findByText(t("agents.nativeChat.approval.inTerminal"));
				return within(text.closest<HTMLElement>('[data-slot="work-agent-asks"]')!);
			};
			const cardButton = { name: t("agents.nativeChat.answer.openTerminal") };
			for (let time = 0; time < 2; time += 1) {
				await ask(terminalOnly);
				const aside = screen.getByRole("complementary", { name: t("work.side.label") });
				expect(within(aside).getByTestId("terminal").textContent).toBe("s-d");
				await waitFor(() => expect(document.activeElement).toBe(input()));
				// The card still says where, and offers no way to what shows already.
				expect((await card()).queryByRole("button", cardButton)).toBeNull();
				fireEvent.click(within(aside).getByRole("button", { name: t("common.close") }));
				expect(screen.queryByTestId("terminal")).toBeNull();
				expect((await card()).getByRole("button", cardButton)).toBeTruthy();
			}
		});

		it("stays away where the conversation's card takes the answer", async () => {
			const [app] = useStore.getState().agents;
			render(
				<TeamChannelsProvider source={directSource(app, "dm")}>
					<WorkDirectConversation row={directRow(app)} />
				</TeamChannelsProvider>,
			);
			await ask({
				...terminalOnly,
				approvalRequest: { toolName: "Bash", summary: "pnpm test", choices: ["approve", "deny"], dialogName: "approve Bash" },
			});
			expect(screen.queryByTestId("terminal")).toBeNull();
		});

		it("comes up once the agent's state is read, as after an alert that started the app", async () => {
			const [app] = useStore.getState().agents;
			render(
				<TeamChannelsProvider source={directSource(app, "dm")}>
					<WorkDirectConversation row={directRow(app)} />
				</TeamChannelsProvider>,
			);
			await ask();
			expect(screen.queryByTestId("terminal")).toBeNull();
			act(() => reads(terminalOnly));
			await waitFor(() => expect(document.activeElement).toBe(input()));
		});

		it("is asked for only until the person goes to another conversation, and only a moment", () => {
			vi.useFakeTimers();
			try {
				const { close, openBeside, select, selectToAnswer } = useWorkConversationStore.getState();
				const asked = () => useWorkConversationStore.getState().answerAsked;
				selectToAnswer("local\nd");
				select("local\nd");
				expect(asked()).toBe("local\nd");
				select("local\nsolo");
				expect(asked()).toBeNull();
				selectToAnswer("local\nd");
				openBeside("local\nsolo");
				expect(asked()).toBeNull();
				selectToAnswer("local\nd");
				close("local\nd");
				expect(asked()).toBeNull();
				selectToAnswer("local\nd");
				vi.advanceTimersByTime(10_000);
				expect(asked()).toBeNull();
			} finally {
				vi.useRealTimers();
			}
		});
	});

	it("goes on beside the conversation once the agent writes its first message", async () => {
		const [app] = useStore.getState().agents;
		const row = directRow(app);
		// The backend that keeps a conversation has a column of its own, so the
		// first message mounts the row anew.
		const { rerender } = render(<WorkDirectConversation key="" row={{ ...row, direct: undefined }} />);
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", openTerminal));
		rerender(<WorkDirectConversation key="local" row={row} />);
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(screen.getAllByTestId("terminal")).toHaveLength(1);
		expect(document.activeElement).toBe(
			within(aside).getByRole("textbox", { name: "terminal input" }),
		);
	});

	it("leaves the keyboard where the person types when the first message moves the terminal", async () => {
		const [app, solo] = useStore.getState().agents;
		const row = directRow(app);
		const screenWith = (direct: boolean) => (
			<>
				<WorkDirectConversation key={String(direct)} row={direct ? row : { ...row, direct: undefined }} />
				<WorkDirectConversation row={directRow(solo)} />
				<input aria-label="elsewhere" />
			</>
		);
		const { rerender } = render(screenWith(false));
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
		const column = document.querySelector<HTMLElement>('[data-work-agent="d"]')!;
		fireEvent.click(within(column).getByRole("button", openTerminal));
		const elsewhere = screen.getByRole("textbox", { name: "elsewhere" });
		elsewhere.focus();
		rerender(screenWith(true));
		// Another conversation open beside it doesn't cost it its terminal.
		expect(screen.getAllByTestId("terminal").map((each) => each.textContent)).toEqual(["s-d"]);
		expect(document.activeElement).toBe(elsewhere);
	});

	it("waits behind the side tab the person has open, and takes no keyboard after a time away", async () => {
		const [app] = useStore.getState().agents;
		const row = directRow(app);
		const unwritten = <WorkDirectConversation key="" row={{ ...row, direct: undefined }} />;
		const { rerender } = render(unwritten);
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", openTerminal));
		expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "terminal input" }));
		act(() => useWorkSideStore.getState().openTab(row.key, "about"));
		// Work is left with the keyboard still in the terminal, and the agent
		// writes meanwhile.
		rerender(<div />);
		await act(async () => {});
		rerender(<WorkDirectConversation key="local" row={row} />);
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		expect(
			within(aside).getByRole("tab", { name: t("work.side.tab.about") }).getAttribute("aria-selected"),
		).toBe("true");
		expect(document.activeElement).toBe(document.body);
		fireEvent.click(screen.getByRole("tab", { name: t("work.side.tab.work") }));
		expect(screen.getByTestId("terminal").textContent).toBe("s-d");
	});

	it("stays while the person uses it, also once there is a conversation to read", async () => {
		mocks.read.mockResolvedValue({ ...transcript, finalResponse: null, entries: [] });
		useWorkConversationStore.setState({ selected: "local\nd", all: false });
		render(<WorkMain />);
		const terminal = await screen.findByTestId("terminal");
		fireEvent.click(screen.getByRole("button", openTerminal));
		mocks.read.mockResolvedValue(transcript);
		act(() =>
			useStore.setState({
				sessionAgentRuntimeState: { "s-d": { ...idleRuntime, revision: "2", turnCompletedCount: "2" } },
			}),
		);
		const conversation = { name: t("agents.nativeChat.conversation") };
		expect(await screen.findByRole("button", conversation)).toBeTruthy();
		expect(screen.getByTestId("terminal")).toBe(terminal);
		expect(document.activeElement).toBe(within(terminal).getByRole("textbox"));
		fireEvent.click(screen.getByRole("button", conversation));
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
	});

	it("leaves the shell to an agent in conversation whose session has ended", () => {
		const app = agent("solo", { worktreePath: "/app" });
		// As after a restart of the app: no Host reports on the session.
		useAgentAttention.setState({ displayStates: { solo: "exited" } });
		render(<WorkDirectConversation row={directRow(app)} />);
		expect(screen.queryByRole("button", openTerminal)).toBeNull();
		expect(screen.getByRole("button", openShell)).toBeTruthy();
	});

	it("is not offered in the place of work that has ended", async () => {
		useWorkConversationStore.setState({ selected: "local\nd", all: false });
		render(<WorkMain />);
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", openTerminal));
		const runtime = (patch: Partial<HmuxAgentRuntimeState>) =>
			act(() => {
				useStore.setState({ sessionAgentRuntimeState: { "s-d": { ...idleRuntime, ...patch } } });
				useAgentAttention.setState({ displayStates: { d: patch.lifecycle ? "exited" : "waiting" } });
			});
		runtime({ lifecycle: "exited" });
		expect(screen.queryByRole("button", openTerminal)).toBeNull();
		runtime({});
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(screen.getByRole("button", openTerminal)).toBeTruthy();
	});
});

it("only opens a terminal-only dialog in the selected direct conversation", () => {
	const row = directRow(agent("solo"));
	const dialog: HmuxAgentRuntimeState = {
		...idleRuntime,
		attention: "input_required",
		attentionId: "folder",
		inputReason: "terminal_dialog",
	};
	useStore.setState({
		sessionAgentRuntimeState: { "s-solo": dialog },
		sessionAgentRuntimeObservers: { "s-solo": { watch: dialog.terminalEpoch } },
	});
	useWorkConversationStore.setState({ selected: "local\nd" });
	render(<WorkDirectConversation row={row} />);
	expect(screen.queryByTestId("terminal")).toBeNull();
	act(() => useWorkConversationStore.setState({ selected: row.key }));
	expect(screen.getByTestId("terminal").textContent).toBe("s-solo");
	const publish = (patch: Partial<HmuxAgentRuntimeState>) =>
		act(() => useStore.setState({ sessionAgentRuntimeState: { "s-solo": { ...dialog, ...patch } } }));
	publish({ questionRequest: {
		questions: [{ question: "Where?", options: [{ label: "Here" }, { label: "There" }] }],
		dialogName: "question: Where?",
	} });
	expect(screen.queryByTestId("terminal")).toBeNull();
	publish({ inputReason: "held_prompts" });
	expect(screen.queryByTestId("terminal")).toBeNull();
	publish({ lifecycle: "exited" });
	expect(screen.queryByTestId("terminal")).toBeNull();
});

it("moves Open agent pane into the conversation title menu when the app knows the agent", () => {
	const app = agent("solo");
	const row = directRow(app);
	const { rerender } = render(<WorkDirectConversation row={row} />);
	const open = { name: t("work.conversation.openPane") };
	expect(screen.queryByRole("button", open)).toBeNull();
	expect(
		screen.getByRole("button", { name: t("work.conversation.showWork") }),
	).toBeTruthy();

	const title = within(screen.getByRole("heading", { name: "Agent solo" })).getByRole("button");
	fireEvent.keyDown(title, { key: "Enter" });
	fireEvent.click(screen.getByRole("menuitem", open));
	expect(mocks.revealAgent).toHaveBeenCalledExactlyOnceWith(app.id);

	rerender(<WorkDirectConversation row={{ ...row, agent: undefined }} />);
	expect(screen.queryByRole("button", open)).toBeNull();
	expect(within(screen.getByRole("heading")).queryByRole("button")).toBeNull();
});

describe("the Work screen, for an agent that never wrote to the person", () => {
	afterEach(() => {
		useWorkConversationStore.setState({ query: null });
		useWorkListChoices.setState(useWorkListChoices.getInitialState());
		useBackendCompatibilityStore.setState({ backends: [] });
	});

	beforeEach(() => {
		useWorkConversationStore.setState({ selected: "local\nd", all: false });
	});

	it.each(["branch/topic", "repo/checkout", "CLAUDE", "Claude Code", "builder", "Agent helper"])(
		"finds and opens a quiet agent by %s", (query) => {
			const helper = agent("helper", {
				name: "builder", provider: "claude", branch: "branch/topic", worktreePath: "/repo/checkout",
			});
			useStore.setState({ agents: [...useStore.getState().agents, helper] });
			useAgentAttention.setState({ displayStates: { helper: "waiting" } });
			useWorkConversationStore.setState({ query });
			render(<WorkConversationList />);
			expect(screen.queryByText("Agent d")).toBeNull();
			fireEvent.click(screen.getByText("Agent helper"));
			expect(useWorkConversationStore.getState().selected).toBe("local\nhelper");
		},
	);

	it("resumes a silent ended agent found by search with its own conversation", async () => {
		const resume = vi.spyOn(recovery, "recoverManagedConversationPane").mockResolvedValue(undefined);
		useAgentAttention.setState({ displayStates: { d: "exited" } });
		useWorkConversationStore.setState({ query: "Agent d" });
		render(<WorkConversationList />);
		expect(screen.getByText("Agent d")).toBeTruthy();
		fireEvent.click(await screen.findByRole("button", { name: t("common.resumeContinue") }));
		await waitFor(() => expect(resume).toHaveBeenCalledExactlyOnceWith("d", "agent:d", "conversation-d"));
	});

	it.each([
		{ state: undefined, lang: "en", label: "Start" },
		{ state: "unknown", lang: "ko", label: "시작" },
	] as const)("starts a kept registration only on request (observation $state)", async ({ state, lang, label }) => {
		const previous = currentLang();
		await ensureLangLoaded(lang);
		setLang(lang);
		onTestFinished(() => setLang(previous));
		let finish!: (result: boolean) => void;
		const start = vi.spyOn(firstStart, "startAgentFirstSessionInPane").mockReturnValue(new Promise((resolve) => { finish = resolve; }));
		const list = directConversations();
		vi.spyOn(list, "getState").mockReturnValue({
			...list.getState(), sources: [{ profile: "local", state: "ready", notSent: [] }],
		});
		if (state) useAgentAttention.setState({ displayStates: { kept: state } });
		useStore.setState({ agents: [agent("kept", { started: false })] });
		render(<WorkConversationList />);
		expect(screen.getByText("Agent kept")).toBeTruthy();
		expect(start).not.toHaveBeenCalled();
		const button = screen.getByRole("button", { name: label });
		if (state) expect(screen.getByText("Agent kept").closest("button")?.querySelector("[data-agent-tone]")).toBeTruthy();
		focusByKeyboard(button);
		expect(screen.getByRole("tooltip").textContent).toBe(label);
		fireEvent.click(button);
		await waitFor(() => expect(start).toHaveBeenCalledExactlyOnceWith("kept", "agent:kept"));
		expect(button.getAttribute("aria-busy")).toBe("true");
		expect(button.getAttribute("aria-label")).toBe(label);
		// The create receipt may arrive before opening the session finishes.
		if (!state) act(() => useStore.setState({ agents: [agent("kept", {
			started: true, runtimeBinding: managedBindingFixture({ sessionId: "s-kept", stopFence: stopFenceFixture() }),
		})] }));
		expect(screen.queryByRole("button", { name: t("common.resumeContinue") })).toBeNull();
		await act(async () => finish(true));
		const after = state ? label : t("common.resumeContinue");
		expect(screen.getByRole("button", { name: after }).hasAttribute("aria-busy")).toBe(false);
	});

	it("puts Start first in a kept agent's menu and starts the same registration", async () => {
		const start = vi.spyOn(firstStart, "startAgentFirstSessionInPane").mockResolvedValue(true);
		useStore.setState({ agents: [agent("kept", { started: false })] });
		render(<WorkConversationList />);
		fireEvent.contextMenu(screen.getByText("Agent kept"));
		const items = screen.getAllByRole("menuitem");
		expect(items[0].textContent?.trim()).toBe(t("plugins.issueTracker.work.start"));
		expect(screen.queryByRole("menuitem", { name: t("common.resumeContinue") })).toBeNull();
		fireEvent.click(items[0]);
		await waitFor(() => expect(start).toHaveBeenCalledExactlyOnceWith("kept", "agent:kept"));
	});

	it("only calls a read timeline empty when its computer can be reached", () => {
		const app = agent("solo");
		const row = directRow(app);
		const source = directSource(app, "dm")!;
		const snapshot = { ...source.snapshot, messages: new Map([[conversationKey("org-test", "dm"), []]]) };
		const list = directConversations();
		const state = { ...list.getState(), sources: [{ profile: "local", state: "ready", notSent: [] }] } as const;
		const read = vi.spyOn(list, "getState").mockReturnValue(state);
		const show = () => (
			<TeamChannelsProvider source={{ ...source, snapshot }}>
				<WorkDirectConversation row={row} />
			</TeamChannelsProvider>
		);
		const view = render(show());
		const empty = () => screen.queryByText(t("work.conversation.nothingYet"));
		expect(empty()).toBeTruthy();
		act(() => useBackendCompatibilityStore.setState({ backends: [{ profileId: "local", remote: null, kind: "unreachable" }] }));
		expect(empty()).toBeNull();
		act(() => useBackendCompatibilityStore.setState({ backends: [] }));
		expect(empty()).toBeTruthy();
		read.mockReturnValue({ ...state, sources: [{ profile: "local", state: "unreachable", notSent: [] }] });
		view.rerender(show());
		expect(empty()).toBeNull();
		expect(screen.getByText(t("agents.quickDispatch.unreachableHere"))).toBeTruthy();
		read.mockReturnValue(state);
		view.rerender(show());
		expect(empty()).toBeTruthy();
	});

	it("keeps an unreachable server's quiet agent selectable without claiming it ended", () => {
		useBackendCompatibilityStore.setState({ backends: [{ profileId: "studio", remote: null, kind: "unreachable" }] });
		useStore.setState({ agents: [agent("away", {
			sessionKind: "ssh",
			runtimeBinding: { ...managedBindingFixture({ sessionId: "s-away" }), source: "ssh", hostId: "host",
				backendProfileId: "studio", commandBridgeNonce: "nonce", createIdempotencyKey: "create-away" },
		})] });
		render(<WorkConversationList />);
		expect(screen.getByText(t("work.conversations.unreachable"))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("common.resumeContinue") })).toBeNull();
		fireEvent.click(screen.getByText("Agent away"));
		expect(useWorkConversationStore.getState().selected).toBe("studio\naway");
		act(() => {
			useBackendCompatibilityStore.setState({ backends: [] });
			useAgentAttention.setState({ displayStates: { away: "exited" } });
		});
		fireEvent.click(screen.getByText(t("work.list.finished.label")));
		expect(screen.getByText("Agent away")).toBeTruthy();
		expect(screen.queryByText(t("work.conversations.unreachable"))).toBeNull();
		expect(screen.getByRole("button", { name: t("common.resumeContinue") })).toBeTruthy();
	});

	it("opens a worker under its lead and restores it from Hidden without a pane", () => {
		useStore.setState({ agents: [agent("child", { runParent: { agentId: "solo" } }), agent("solo")] });
		render(<WorkConversationList />);
		const child = () => screen.getByText("Agent child");
		expect(child().closest("li")?.previousElementSibling?.textContent).toContain("Agent solo");
		expect(child().closest("button")?.dataset.under).toBe("true");
		fireEvent.contextMenu(child());
		fireEvent.click(screen.getByText(t("common.hideFromList")));
		expect(screen.queryByText("Agent child")).toBeNull();
		fireEvent.click(screen.getByText(t("work.row.hidden", { count: 1 })));
		fireEvent.click(child());
		expect(useWorkConversationStore.getState().selected).toBe("local\nchild");
		fireEvent.contextMenu(child());
		fireEvent.click(screen.getByText(t("work.row.restore")));
		expect(child().closest("button")?.dataset.under).toBe("true");
	});

	it.each(["closed", "popout"])("opens the quiet agent of a %s Space in Work without switching Spaces", async (kind) => {
		const { spaces } = useStore.getState();
		useStore.setState({
			spaces: kind === "closed" ? spaces : [...spaces, { id: "other", kind: "popout", name: "Window", originSpaceId: "space-a" }],
			layouts: { other: { panels: { slot: { contentComponent: "agent", params: { agentRef: { agentId: "d" } } } } } },
		});
		useWorkConversationStore.setState({ selected: "local\nsolo" });
		render(<><WorkConversationList /><WorkMain /></>);
		fireEvent.click(screen.getByText("Agent d"));
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
		expect(composerOf(screen.getByRole("region", { name: t("work.conversation.label") }))).toBeTruthy();
		expect(useStore.getState().activeSpaceId).toBe("space-a");
		expect(mocks.revealAgent).not.toHaveBeenCalled();
	});

	it("focuses the requested reader's existing direct conversation exactly once", async () => {
		const [app] = useStore.getState().agents;
		const row = directRow(app);
		useWorkConversationStore.getState().requestComposer(row.key);
		render(
			<TeamChannelsProvider source={directSource(app, "dm")}>
				<WorkDirectConversation row={row} />
			</TeamChannelsProvider>,
		);
		const field = await screen.findByPlaceholderText(t("team.composer.placeholder", { name: "Agent d" }));
		expect(document.activeElement).toBe(field);
		expect(useWorkConversationStore.getState().compose).toBeNull();
	});

	it.each([false, true])("opens the local reader ready to write with a recorded transcript: %s", async (recorded) => {
		const previous = currentLang();
		setLang("en");
		onTestFinished(() => setLang(previous));
		const reader = recorded ? recordedAgent("codex") : agent("solo", { provider: "gemini" });
		useStore.setState({ agents: [agent("orbit", { provider: "gemini" }), reader] });
		useWorkConversationStore.setState({ selected: "local\norbit" });
		useAgentAttention.setState({ waitingReviews: [{ ...waitingReview, readerId: reader.id, canAnswer: false }] });
		render(<WorkMain />);
		fireEvent.click(await screen.findByRole("link", { name: "Write to Finch" }));
		const field = recorded
			? await screen.findByRole("textbox", { name: t("agents.chat.composerLabel") })
			: await screen.findByPlaceholderText(t("team.composer.placeholder", { name: "Agent solo" }));
		await waitFor(() => expect(document.activeElement).toBe(field));
		expect(useWorkConversationStore.getState().compose).toBeNull();
	});

	it("marks the waiting conversation and shows the review even before the first direct message", async () => {
		useWorkConversationStore.setState({ selected: "local\nd" });
		render(<><div data-testid="list"><WorkConversationList /></div><WorkMain /></>);
		await screen.findByText("Fix the flaky test");
		const tone = (name: string) => within(screen.getByTestId("list")).getByText(name).closest("button")!.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone;
		act(() => useAgentAttention.setState({ waitingReviews: [{ ...waitingReview, authorId: "d" }] }));
		expect(tone("Agent d")).toBe("attention");
		expect(tone("Agent solo")).not.toBe("attention");
		expect(screen.getByText(/7ac412e/)).toBeTruthy();
		act(() => useAgentAttention.setState({ waitingReviews: [] }));
		expect(tone("Agent d")).not.toBe("attention");
		expect(screen.queryByText(/7ac412e/)).toBeNull();
	});

	it.each([
		{ view: "a transcript", app: recordedAgent("codex"), transcript: true },
		{ view: "the first message box", app: agent("solo", { provider: "gemini" }), transcript: false },
	])("opens the counted changes above the composer in $view before a direct conversation exists", async ({ app, transcript }) => {
		const stat = vi.spyOn(diffReview, "agentDiffStat").mockResolvedValue({
			baseRef: "main", mergeBase: "b",
			files: [
				{ path: "a.ts", oldPath: null, status: "M", added: 2, deleted: 1 },
				{ path: "b.ts", oldPath: null, status: "A", added: 4, deleted: 0 },
			],
		});
		useStore.setState({ agents: [app, agent("other", { worktreePath: "/other" })] });
		useWorkConversationStore.setState({ selected: `local\n${app.id}` });
		render(<><WorkConversationList /><WorkMain /></>);
		const content = await screen.findByText(transcript ? "Fix the flaky test" : t("work.conversation.nothingYet"));
		const action = (await screen.findByText(t("work.review.files", { n: 2, base: "main" }))).closest("button")!;
		expect(stat).toHaveBeenCalledExactlyOnceWith(app.worktreePath);
		expect(action.textContent).toContain("+6 −1");
		expect(content.compareDocumentPosition(action) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		const box = transcript
			? composerOf(screen.getByRole("region", { name: t("work.conversation.label") }))
			: screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent solo" }));
		expect(action.nextElementSibling?.contains(box)).toBe(true);
		fireEvent.click(action);
		expect(screen.getByRole("tabpanel", { name: t("work.review.open") })).toBeTruthy();
		expect(useWorkSideStore.getState().byRow.get(`local\n${app.id}`)?.tab).toBe("review");
	});

	it.each(["lead", "person"])("keeps the transcript and sends a first message to a resting terminal started by a %s", async (by) => {
		const app = { ...recordedAgent("codex"), ...(by === "lead" ? { runParent: { agentId: "solo" } } : {}) };
		const row = directRow(app);
		const since = Date.now() - 180_000;
		useStore.setState({ agents: [app], sessionAgentRuntimeState: {} });
		useAgentAttention.setState({ displayStates: { d: "exited" }, restingSince: { d: since } });
		const list = directConversations();
		const open = vi.spyOn(list, "openWith").mockResolvedValue({ conversation: "dm", principal: "prn-d" });
		const command = vi.fn().mockResolvedValue({ answer: "posted", with: { seq: 1 } });
		vi.spyOn(list, "workspaceOf").mockReturnValue({
			organization: "org-test", client: { command },
		} as unknown as ReturnType<typeof list.workspaceOf>);
		const { rerender } = render(<WorkDirectConversation row={{ ...row, direct: undefined }} />);
		expect(await screen.findByText("Fix the flaky test")).toBeTruthy();
		const line = screen.getByText(t("work.conversation.resting", { time: momentLabel(since, Date.now()) }));
		const box = screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent d" }));
		act(() => useAgentAttention.setState({ restingAfterFailure: { d: true } }));
		expect(line.textContent?.startsWith(t("agents.chat.lifecycle.turn_failed"))).toBe(true);
		// One whose provider then exited on its own says no failed turn.
		act(() => useStore.setState({
			hmuxSessionMetadata: hmuxSessionMetadataFixture({
				sessionId: "s-d",
				failure: {
					correlationId: "f", sessionId: "s-d", workspaceId: "workspace-1", terminalEpoch: "terminal-1",
					code: "provider_exited", phase: "provider_runtime", summary: "", exitKind: "provider_error",
					exitCode: 1, occurredUnixMs: "5", retryPosture: "never",
				},
			}),
		}));
		expect(line.textContent).not.toContain(t("agents.chat.lifecycle.turn_failed"));
		act(() => useStore.setState({ hmuxSessionMetadata: {} }));
		expect(line.compareDocumentPosition(box) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		expect(screen.queryByText(t("work.conversation.nothingYet"))).toBeNull();
		fireEvent.change(box, { target: { value: "Continue" } });
		await act(async () => { fireEvent.submit(box.closest("form")!); });
		expect(box).toHaveProperty("value", "");
		expect(open).toHaveBeenCalledExactlyOnceWith("local", app.id);
		expect(command).toHaveBeenCalledWith("org-test", expect.objectContaining({
			do: "post", conversation: "dm", body: "Continue",
		}));
		rerender(<WorkDirectConversation row={row} />);
		expect(screen.getByRole("button", { name: t("work.conversation.showWork") })).toBeTruthy();
		expect(screen.queryByText("Fix the flaky test")).toBeNull();
	});

	it.each(["codex", "antigravity"] as const)("shows the %s timeline and composer", async (provider) => {
		useStore.setState({ agents: [recordedAgent(provider)] });
		mocks.read.mockResolvedValue({ ...transcript, provider });
		render(<WorkMain />);
		const work = document.querySelector<HTMLElement>(
			'[data-work-agent="d"]',
		) as HTMLElement;
		expect(work).toBeTruthy();
		const conversation = within(work).getByRole("region", {
			name: t("work.conversation.label"),
		});
		expect(
			await within(conversation).findByText("Fix the flaky test"),
		).toBeTruthy();
		expect(mocks.read).toHaveBeenCalledWith(provider, transcript.conversationId, {
			includeTools: true,
			after: undefined,
		});
		expect(composerOf(conversation)).toBeTruthy();
		// Its work is what shows: no second head with a way to show it.
		expect(
			screen.queryByRole("button", { name: t("work.conversation.showWork") }),
		).toBeNull();
		expect(
			screen.queryByText(t("work.conversation.nothingYet")),
		).toBeNull();
	});

	it("shows the agent's terminal, without the composer, where its conversation has nothing to show yet", async () => {
		mocks.read.mockResolvedValue({ ...transcript, finalResponse: null, entries: [] });
		render(<WorkMain />);
		const work = document.querySelector<HTMLElement>(
			'[data-work-agent="d"]',
		) as HTMLElement;
		const [d] = useStore.getState().agents;
		// The conversation was read, and the read came to nothing.
		await waitFor(() =>
			expect(
				nativeTranscriptReads.snapshot(nativeAgentChatOwnerKey(d)),
			).toBeDefined(),
		);
		expect(within(work).getByTestId("terminal").textContent).toBe("s-d");
		expect(
			within(work).queryByRole("textbox", {
				name: t("agents.chat.composerLabel"),
			}),
		).toBeNull();
	});

	it("shares the title menu pin with the agent and its Work list row", () => {
		const agy = agent("agy", { provider: "antigravity" });
		useStore.setState({
			agents: [...useStore.getState().agents, agy],
			pinnedPanes: {},
		});
		useWorkConversationStore.setState({ selected: "local\nagy", all: true });
		render(
			<>
				<WorkConversationList />
				<WorkMain />
			</>,
		);
		const title = within(
			screen.getByRole("heading", { name: "Agent agy" }),
		).getByRole("button");
		fireEvent.keyDown(title, { key: "Enter" });
		fireEvent.click(
			screen.getByRole("menuitem", { name: t("workspace.pane.pin") }),
		);
		// Its row stands under the list's Pinned heading, which is its pin there.
		const pinnedGroup = () =>
			[
				...document.querySelectorAll<HTMLElement>('[data-slot="work-group"]'),
			].find(
				(group) =>
					group.querySelector("h3")?.textContent === t("spaces.pane.pinned"),
			);
		expect(pinnedGroup()?.textContent).toContain("Agent agy");
		fireEvent.keyDown(title, { key: "Enter" });
		fireEvent.click(
			screen.getByRole("menuitem", { name: t("workspace.pane.unpin") }),
		);
		expect(pinnedGroup()).toBeUndefined();
	});

	it("opens the live dialog beside the first draft once per question without taking focus", () => {
		const key = "local\nother";
		const session = "s-other";
		const dialog: HmuxAgentRuntimeState = {
			...idleRuntime,
			attention: "input_required",
			attentionId: "folder",
			inputReason: "terminal_dialog",
		};
		const publish = (runtime: HmuxAgentRuntimeState) =>
			act(() => useStore.setState({ sessionAgentRuntimeState: { [session]: runtime } }));
		useStore.setState({
			agents: [agent("other", { provider: "gemini" })],
			sessionAgentRuntimeObservers: { [session]: { watch: dialog.terminalEpoch } },
		});
		useWorkConversationStore.setState({ selected: key, all: false });
		render(<WorkMain />);
		const input = screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Agent other" }));
		input.focus();
		fireEvent.change(input, { target: { value: "Keep this draft" } });
		publish(dialog);
		expect(screen.getByTestId("terminal").textContent).toBe(session);
		expect(document.activeElement).toBe(input);
		expect(screen.getByDisplayValue("Keep this draft")).toBe(input);
		expect(mocks.open).not.toHaveBeenCalled();
		expect(mocks.revealAgent).not.toHaveBeenCalled();
		const aside = screen.getByRole("complementary", { name: t("work.side.label") });
		fireEvent.click(within(aside).getByRole("button", { name: t("common.close") }));
		publish({ ...dialog, revision: "2" });
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(document.querySelector('[data-slot="team-agent-now"] button')).toBeTruthy();
		publish({ ...dialog, attentionId: "next", inputReason: "first_run_prompt" });
		expect(screen.getByTestId("terminal").textContent).toBe(session);
		publish(idleRuntime);
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(screen.getByDisplayValue("Keep this draft")).toBe(input);
		fireEvent.change(input, { target: { value: "" } });
	});

	it("ignores an old observation and leaves the person's selected tab alone", () => {
		const key = "local\nother";
		const session = "s-other";
		useStore.setState({
			agents: [agent("other", { provider: "gemini" })],
			sessionAgentRuntimeState: { [session]: {
				...idleRuntime, attention: "input_required", inputReason: "terminal_dialog", attentionId: "folder",
			} },
			sessionAgentRuntimeObservers: { [session]: { watch: "newer" } },
		});
		useWorkConversationStore.setState({ selected: key, all: false });
		render(<WorkMain />);
		expect(screen.queryByTestId("terminal")).toBeNull();
		act(() => useWorkSideStore.getState().openTab(key, "about"));
		act(() => useStore.setState({
			sessionAgentRuntimeObservers: { [session]: { watch: idleRuntime.terminalEpoch } },
		}));
		expect(screen.getByRole("complementary", { name: t("work.side.label") })).toBeTruthy();
		expect(screen.queryByTestId("terminal")).toBeNull();
	});

	it("gives an agent whose provider shows no box here a box to write to it first (#3111)", () => {
		useStore.setState({
			agents: [
				...useStore.getState().agents,
				agent("other", { provider: "gemini" }),
			],
		});
		useWorkConversationStore.setState({ selected: "local\nother", all: false });
		render(<WorkMain />);
		expect(screen.getByText(t("work.conversation.nothingYet"))).toBeTruthy();
		expect(screen.getByRole("button", { name: t("team.composer.attach") })).toBeTruthy();
		expect(mocks.terminal).not.toHaveBeenCalled();
		expect(
			screen.getByPlaceholderText(
				t("team.composer.placeholder", { name: "Agent other" }),
			),
		).toBeTruthy();
		// Its work is a click away, beside the conversation.
		fireEvent.click(
			screen.getByRole("button", { name: t("work.conversation.showWork") }),
		);
		expect(screen.getByTestId("terminal").textContent).toBe("s-other");
		expect(mocks.open).not.toHaveBeenCalled();
		const aside = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		fireEvent.click(
			within(aside).getByRole("button", { name: t("common.close") }),
		);
		expect(screen.queryByTestId("terminal")).toBeNull();
	});

	it("gives the Work conversation box and the right side session box distinct accessible names even after typing into both", async () => {
		const app = useStore.getState().agents.find((each) => each.id === "d")!;
		const convId = "dm-d";
		const row: WorkRow = {
			key: `local\n${app.id}`,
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
				key: `local\n${convId}`,
				conversation: convId,
				kind: "dm",
				with: [
					{
						principal: "prn-d",
						kind: "agent",
						agentId: app.id,
						name: app.displayName ?? app.name,
					},
				],
				newest: { seq: 1, atMs: 1000, author: "prn-d", text: "Ready", files: 0 },
				unread: 0,
				lastReadSeq: 1,
				source: { profile: "local" },
				notSent: false,
			},
		};
		const source = directSource(app, convId);

		useWorkSideStore.getState().openTab(row.key, "work");
		render(
			<TeamChannelsProvider source={source}>
				<WorkDirectConversation row={row} />
			</TeamChannelsProvider>,
		);

		expect(await screen.findByText("Fixed the flaky test")).toBeTruthy();

		const leftName = t("team.composer.placeholder", {
			name: app.displayName ?? app.name,
		});
		const rightName = t("work.side.work.composerLabel");
		expect(leftName).not.toBe(rightName);

		const leftBox = screen.getByRole("textbox", {
			name: leftName,
		}) as HTMLTextAreaElement;
		const rightBox = screen.getByRole("textbox", {
			name: rightName,
		}) as HTMLTextAreaElement;
		expect(screen.getAllByRole("textbox")).toEqual([leftBox, rightBox]);

		// Both accessible names stay distinct even after the person types and
		// placeholders disappear.
		fireEvent.change(leftBox, { target: { value: "Update on the thread" } });
		fireEvent.change(rightBox, { target: { value: "Run the unit tests" } });
		expect(leftBox.getAttribute("aria-label")).toBe(leftName);
		expect(rightBox.getAttribute("aria-label")).toBe(rightName);
		expect(leftBox.getAttribute("aria-label")).not.toBe(
			rightBox.getAttribute("aria-label"),
		);
	});
});

describe("the question whether a repository may use the cloud (#4429)", () => {
	const started = (cloudOffer = true) => ({
		requestId: "req-1", agentId: "solo", name: "Agent solo", profile: "local", conversation: "dm", seq: 0, place: "/app",
		...(cloudOffer ? { cloudOffer: { provider: "codex" as const, body: {} } } : {}),
	});
	const show = (author: string) => {
		const app = agent("solo", { worktreePath: "/app" });
		render(
			<TeamChannelsProvider source={directSource(app, "dm", { author })}>
				<WorkDirectConversation row={directRow(app)} />
			</TeamChannelsProvider>,
		);
		return { line: document.querySelector('[data-slot="work-new-started"]'), question: screen.queryByTestId("cloud-offer") };
	};

	it("stands on its own after the agent's first message, until the person writes", () => {
		useWorkNewStore.setState({ started: started() });
		const answered = show("prn-d");
		expect(answered.line).toBeNull();
		expect(answered.question?.textContent).toBe("req-1");
		cleanup();
		expect(show("prn-me").question).toBeNull();
	});

	it("isn't there after a start that has nothing to ask", () => {
		useWorkNewStore.setState({ started: started(false) });
		expect(show("prn-d").question).toBeNull();
	});
});

describe("N12: post-start worktree path visibility and copy", () => {
	it("shows a separate-copy note with a copyable worktree path button when started in a worktree", async () => {
		const worktreePath = "/app/.worktrees/agent-solo";
		const app = agent("solo", { worktreePath });
		const row = directRow(app);
		useWorkNewStore.setState({
			started: {
				requestId: "req-1",
				agentId: app.id,
				name: "Agent solo",
				profile: "local",
				conversation: "dm",
				seq: 1,
				place: "/app",
				worktreePath,
			},
		});
		render(
			<TeamChannelsProvider source={directSource(app, "dm")}>
				<WorkDirectConversation row={row} />
			</TeamChannelsProvider>,
		);

		const startedBanner = document.querySelector('[data-slot="work-new-started"]');
		expect(startedBanner?.textContent).toContain(
			t("work.new.started", { name: "Agent solo", place: "/app" }),
		);
		const worktreeRow = document.querySelector('[data-slot="work-new-started-worktree"]');
		expect(worktreeRow?.textContent).toContain(t("work.new.startedWorktreeNote"));
		const copyButton = screen.getByRole("button", {
			name: t("work.new.copyWorktreePath"),
		});
		expect(copyButton.textContent).toContain(worktreePath);

		await act(async () => {
			fireEvent.click(copyButton);
		});
		expect(mocks.writeText).toHaveBeenCalledExactlyOnceWith(worktreePath);
		expect(
			screen.getByRole("button", { name: t("common.copiedToClipboard") }),
		).toBe(copyButton);
	});

	it("omits the separate-copy note when started in the project's own checkout or cloud", () => {
		const app = agent("solo", { worktreePath: "/app" });
		const row = directRow(app);
		useWorkNewStore.setState({
			started: {
				requestId: "req-2",
				agentId: app.id,
				name: "Agent solo",
				profile: "local",
				conversation: "dm",
				seq: 1,
				place: "/app",
			},
		});
		const view = render(
			<TeamChannelsProvider source={directSource(app, "dm")}>
				<WorkDirectConversation row={row} />
			</TeamChannelsProvider>,
		);
		expect(document.querySelector('[data-slot="work-new-started"]')).not.toBeNull();
		expect(
			document.querySelector('[data-slot="work-new-started-worktree"]'),
		).toBeNull();

		act(() =>
			useWorkNewStore.setState({
				started: {
					requestId: "req-3",
					agentId: app.id,
					name: "Agent solo",
					profile: "local",
					conversation: "dm",
					seq: 1,
					place: "Claude Cloud",
					cloud: true,
				},
			}),
		);
		view.rerender(
			<TeamChannelsProvider source={directSource(app, "dm")}>
				<WorkDirectConversation row={row} />
			</TeamChannelsProvider>,
		);
		expect(
			document.querySelector('[data-slot="work-new-started-worktree"]'),
		).toBeNull();
	});

	it("shows the waiting line for an unlisted headless Chat agent waiting for approval (#5195)", () => {
		const headless = agent("headless", {
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-headless",
			},
		});
		const row: WorkRow = { ...directRow(headless), agent: undefined };
		useStore.setState({
			agents: [],
			structuredAgentRuntimeTiers: {
				local: {
					headless: {
						agentId: "headless",
						interactionSessionId: "interaction-headless",
						lifecycle: "running",
						activity: "waiting",
						attention: "approval_required",
						attentionId: "req-1",
						timelineEpoch: "timeline-1",
						turnCompletedSequence: "0",
					},
				},
			},
		});
		render(
			<TeamChannelsProvider source={directSource(headless, "dm")}>
				<WorkDirectConversation row={row} />
			</TeamChannelsProvider>,
		);
		expect(document.querySelector('[data-slot="team-agent-now"]')?.textContent).toContain(
			t("agents.status.approvalRequired"),
		);

		// A departed unlisted agent (`here === false`) ignores stale backend chat activity.
		cleanup();
		const departedRow: WorkRow = {
			...row,
			direct: {
				...row.direct!,
				with: [{ principal: "p", kind: "agent", agentId: "headless", here: false }],
			},
		};
		render(
			<TeamChannelsProvider source={directSource(headless, "dm")}>
				<WorkDirectConversation row={departedRow} />
			</TeamChannelsProvider>,
		);
		expect(document.querySelector('[data-slot="team-agent-now"]')).toBeNull();
	});
});
