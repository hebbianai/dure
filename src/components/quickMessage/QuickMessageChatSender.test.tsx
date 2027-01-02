// @vitest-environment jsdom

import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isAgentUnread, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { openWorkMessage } from "@/lib/agents/attachmentPrompt";
import type {
	AgentPendingRequestV1,
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import type { AgentConversationInvalidationV1, DureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import { DureBackendRequestError, dureBackendInvokeFailure } from "@/lib/ipc/dureBackend";
import { privateRefusalMessage } from "@/lib/work/privateDetails";
import { privateDetailRefusal } from "@/test/privateDetailRefusal";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { installQuickMessageHost } from "@/lib/quickMessage/quickMessageHost";
import type { QuickTarget } from "@/lib/quickMessage/quickMessageModel";
import { type QuickPromptPort, quickChatPromptAgent, useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import type { QuickMessageAsk, QuickMessageIntent, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { windowChatViews } from "@/lib/team/chatViews";
import { cloudProvider } from "@/lib/work/cloudPlace";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { useStore } from "@/store";
import { conversationClientFixture } from "@/test/agentConversationClientFixture";
import { agentFixture } from "@/test/agentFixtures";
import { agentLaunchSelectionFixture } from "@/test/agentLaunchSelectionFixture";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent, Project } from "@/types";
import workMessages from "../../../crates/dure-app/testdata/work-message-v1.json";

const mocks = vi.hoisted(() => ({
	/** The backend's conversation client, as the test at hand answers. */
	client: undefined as Record<PropertyKey, unknown> | undefined,
	/** The conversations this window holds a lease on, one entry a lease. */
	leases: [] as string[],
	/** Each time a transcript is drawn. */
	transcript: vi.fn(),
	saveFiles: vi.fn(),
	/** The agent's launch settings, as Work's box reads them. */
	launch: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAgentConversation", async (original) => ({
	...(await original<object>()),
	// The window keeps one client per backend: each test's answers stand
	// behind it.
	createDureAgentConversationClient: () => new Proxy({}, { get: (_client, method) => mocks.client?.[method] }),
}));
vi.mock("@/lib/agents/chat/agentChatSubmissionStore", async (original) => {
	const { memorySubmissionStore } = await import("@/test/agentConversationClientFixture");
	const { store, stored } = memorySubmissionStore();
	return {
		...(await original<object>()),
		// The sends the sessions keep, in memory, each conversation's its own.
		agentChatSubmissionStore: {
			...store,
			list: async (agentId: string, interactionSessionId: string) =>
				[...stored.values()].filter(
					(input) => input.agentId === agentId && input.request.interactionSessionId === interactionSessionId,
				),
		},
	};
});
vi.mock("@/lib/agents/chat/agentChatSessionRuntime", async (original) => {
	const real = await original<typeof import("@/lib/agents/chat/agentChatSessionRuntime")>();
	return {
		...real,
		acquireAgentChatSession: (input: Parameters<typeof real.acquireAgentChatSession>[0]) => {
			const lease = real.acquireAgentChatSession(input);
			mocks.leases.push(input.interactionSessionId);
			return {
				controller: lease.controller,
				release: () => {
					mocks.leases.splice(mocks.leases.indexOf(input.interactionSessionId), 1);
					lease.release();
				},
			};
		},
	};
});
vi.mock("@/components/agents/chat/AgentChatTranscript", async (original) => {
	const real = await original<typeof import("@/components/agents/chat/AgentChatTranscript")>();
	const { createElement } = await import("react");
	return {
		...real,
		AgentChatTranscript: (props: Parameters<typeof real.AgentChatTranscript>[0]) => {
			mocks.transcript();
			return createElement(real.AgentChatTranscript, props);
		},
	};
});
vi.mock("@/lib/files/sessionFileTransfer", async (original) => ({
	...(await original<object>()),
	saveChatSessionAttachments: (...args: unknown[]) => mocks.saveFiles(...args),
}));
vi.mock("@/components/work/useWorkLaunchSelection", () => ({
	useWorkLaunchSelection: () => ({ launch: mocks.launch(), busy: false }),
}));
vi.mock("@/components/terminal/TerminalView", () => ({ TerminalView: () => null }));
// The main window, by its label: without one a window says no view at all,
// and nothing here could tell that this sender says none.
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ label: "main" }) }));

import { QuickMessagePromptSender } from "@/components/quickMessage/QuickMessagePromptSender";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversation } from "@/components/work/WorkConversation";

const project = { id: "project-1", name: "api", path: "/repo", kind: "local" } as Project;
const routeAuthority = testDureBackendRouteAuthority("backend", "one");

let made = 0;
/** A local Chat agent and its conversation, new for each test: the window
 * keeps a session for a while after its last surface has gone. */
function chatAgent(provider: Agent["provider"] = "claude") {
	made += 1;
	const agent = agentFixture({
		id: `chatty-${made}`,
		name: "chatty",
		provider,
		sessionId: `session-${made}`,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: `interaction-${made}`,
		},
	});
	const draft = { agentId: agent.id, backendProfileId: "local", interactionSessionId: `interaction-${made}` };
	return {
		agent,
		row: `local\n${agent.id}`,
		draft,
		/** Its conversation as the backend has it. */
		page(more: Partial<AgentTimelinePageV1> = {}): AgentTimelinePageV1 {
			const base = chatComposerSessionFixture(provider).page as AgentTimelinePageV1;
			return {
				...base,
				liveText: [],
				binding: {
					...base.binding,
					agentId: agent.id,
					interactionSessionId: draft.interactionSessionId,
					providerConversationRef: "thread-1",
				},
				...more,
			};
		},
	};
}
type Chat = ReturnType<typeof chatAgent>;

const row = (sequence: number, itemId: string, body: AgentTimelineRowV1["item"]["body"]): AgentTimelineRowV1 => ({
	cursor: { epoch: "timeline-1", sequence },
	item: { itemId, turnId: null, clientMessageId: null, providerMessageId: null, createdAtMs: sequence, body },
});
/** The provider's exit, as the timeline records it. */
const exitRow = (sequence: number) =>
	row(sequence, `lifecycle-${sequence}`, { type: "lifecycle", state: "session_exited", detail: '{"code":143,"signal":null}' });
/** What the provider says it can be asked with a slash. */
const commandsRow = (sequence: number) =>
	row(sequence, "commands", {
		type: "provider_evidence",
		namespace: "provider.claude",
		kind: "provider_commands",
		value: {
			commands: [
				{ name: "compact", description: "Clear history but keep a summary" },
				{ name: "clear", description: "Provider clear" },
			],
		},
	});
const withRows = (page: AgentTimelinePageV1, ...rows: AgentTimelineRowV1[]): Partial<AgentTimelinePageV1> => ({
	rows: [...page.rows, ...rows],
	finalCursor: rows[rows.length - 1]?.cursor ?? page.finalCursor,
});

function pending(chat: Chat, kind: "permission" | "question", payload: unknown): AgentPendingRequestV1 {
	return {
		interactionSessionId: chat.draft.interactionSessionId,
		runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
		request: { requestId: "request-1", kind, turnId: "turn-1", clientMessageId: "message-1", payload, createdAtMs: 1 },
	};
}

/** The backend over `page`, which a test may change and then say so
 * (`changed`). `calls` names each thing the window asked of it, in order. */
function backend(chat: Chat, page: AgentTimelinePageV1, overrides: Partial<DureAgentConversationClient> = {}) {
	const calls: string[] = [];
	let invalidate: (event: AgentConversationInvalidationV1) => void = () => {};
	const deliverInput = vi.fn(async () => "started" as const);
	const client = conversationClientFixture(
		() => page,
		{
			read: async (request) => ({
				backend: routeAuthority.backend,
				routeAuthority,
				read: {
					type: "page",
					page: { ...page, rows: page.rows.filter((each) => each.cursor.sequence > (request.cursor?.sequence ?? 0)) },
				},
			}),
			subscribe: async (_request, onInvalidation) => {
				invalidate = onInvalidation;
				return {
					backend: routeAuthority.backend,
					routeAuthority,
					initial: { type: "page", page },
					subscriptionId: "test",
					close: async () => {},
				};
			},
			deliverInput,
			...overrides,
		},
		routeAuthority,
	);
	mocks.client = Object.fromEntries(
		Object.entries(client).map(([method, run]) => [
			method,
			(...args: unknown[]) => {
				calls.push(method);
				return (run as (...args: unknown[]) => unknown)(...args);
			},
		]),
	);
	return {
		calls,
		deliverInput: (overrides.deliverInput as typeof deliverInput | undefined) ?? deliverInput,
		/** What was delivered, as text. */
		delivered: () => JSON.stringify(((overrides.deliverInput as typeof deliverInput | undefined) ?? deliverInput).mock.calls),
		async changed(change: Partial<AgentTimelinePageV1>) {
			Object.assign(page, change);
			await act(async () => {
				invalidate({
					kind: "changed",
					interactionSessionId: chat.draft.interactionSessionId,
					timelineCursor: page.finalCursor,
					kinds: ["timeline"],
				});
			});
		},
	};
}

/** The box is open with the agent chosen: the host wants its composer. */
function want(chat: Chat) {
	const target = agentSessionWindowTarget(chat.agent);
	if (target?.kind !== "chat") throw new Error("Not a Chat agent");
	act(() => useQuickPrompt.getState().want({ ...quickChatPromptAgent(chat.agent, target.profile, true), row: chat.row }));
}
const port = () => useQuickPrompt.getState().port;
/** The composer, once it has said whether it takes a message. */
const composer = async () => {
	await waitFor(() => {
		expect(port()).toBeDefined();
		expect(port()?.unread).toBeUndefined();
	});
	return port() as QuickPromptPort;
};
/** What the composer says of Send now. */
const says = () => {
	const { held, unread, inDure, sending, failure } = port() ?? {};
	return { held, unread, inDure, sending, failure };
};
/** Asks the composer for Send, as the host does, and waits for how it
 * ended. The send starts once the composer has drawn the draft it sends. */
async function sendBy(submit: () => Promise<unknown>): Promise<unknown> {
	let asked: Promise<unknown> = Promise.resolve();
	act(() => {
		asked = submit();
	});
	let sent: unknown;
	await act(async () => {
		sent = await asked;
	});
	return sent;
}
/** The host writes the box's words into the agent's draft, and says so. */
const write = (chat: Chat, text: string, attachments: DroppedFilePayload[] = []) =>
	act(() => {
		useStore.getState().updateChatDraft(chat.draft, () => ({ text, attachments }));
		port()?.edited();
	});
const draftText = (chat: Chat) =>
	useStore.getState().chatDrafts[chat.agent.id]?.[JSON.stringify([chat.draft.backendProfileId, chat.draft.interactionSessionId])]
		?.text ?? "";
/** Lets what the window asked of the backend be answered. */
const settle = () =>
	act(async () => {
		await new Promise((resolve) => setTimeout(resolve, 20));
	});

/** A Chat agent in the app, its backend, and the sender mounted as the app
 * mounts it. */
function stage(more: (chat: Chat) => Partial<AgentTimelinePageV1> = () => ({}), provider: Agent["provider"] = "claude") {
	const chat = chatAgent(provider);
	const there = backend(chat, chat.page(more(chat)));
	useStore.setState({ agents: [chat.agent], projects: [project] });
	const view = render(<QuickMessagePromptSender />);
	return { chat, ...there, view };
}

/** The hosts a test started, stopped after it. */
const hosts: (() => void)[] = [];
/** This window's own host of the box (quickMessageHost.ts) over the sender
 * it runs: `tell` is the box's side, `states` what the box was told. The
 * agent is the box's one recipient. */
function hostOver(chat: Chat) {
	const target = agentSessionWindowTarget(chat.agent);
	if (target?.kind !== "chat") throw new Error("Not a Chat agent");
	const recipient: QuickTarget = {
		recipient: { id: chat.row, name: chat.agent.name, waits: false, kind: "prompt", files: true },
		profile: "local",
		agentId: chat.agent.id,
		prompt: quickChatPromptAgent(chat.agent, target.profile, true),
	};
	const states: QuickMessageState[] = [];
	let heard: (intent: QuickMessageIntent) => void = () => {};
	const hide = vi.fn(async () => {});
	hosts.push(
		installQuickMessageHost({
			available: () => true,
			publish: async (state) => void states.push(state),
			onIntent: async (listener) => {
				heard = listener;
				return () => {};
			},
			hide,
			read: () => [recipient],
			follow: () => () => {},
			host: "host-1",
		}),
	);
	const last = () => states[states.length - 1];
	return {
		hide,
		last,
		/** The box says `ask`, done on the state numbered `on`: the last it was
		 * told, unless the person did it on an earlier one. */
		tell: (ask: QuickMessageAsk, on = last()?.rev ?? 0) =>
			act(async () => {
				heard({ ...ask, from: "box-1", on: { host: "host-1", rev: on } });
				await new Promise((resolve) => setTimeout(resolve, 20));
			}),
	};
}

beforeEach(() => {
	vi.clearAllMocks();
	mocks.launch.mockReturnValue(undefined);
	mocks.saveFiles.mockResolvedValue(["/saved/notes.txt"]);
});
afterEach(() => {
	for (const stop of hosts.splice(0)) stop();
	cleanup();
	mocks.client = undefined;
	useQuickPrompt.setState(useQuickPrompt.getInitialState(), true);
	useAgentAttention.setState({ displayStates: {}, turns: {}, readMarks: {}, watchedFinishes: {} });
	usePreviousBackendStore.setState(usePreviousBackendStore.getInitialState(), true);
	useStore.setState({ agents: [], projects: [], chatDrafts: {} });
	useWindowSidebarStore.setState(useWindowSidebarStore.getInitialState(), true);
	vi.restoreAllMocks();
});

describe("QuickMessageChatSender", () => {
	it("stands only while the box is open with the Chat agent chosen, and draws nothing", async () => {
		const { chat, calls, view } = stage();
		// The box is closed: no session is held, and the backend is asked nothing.
		expect(mocks.leases).toEqual([]);
		expect(calls).toEqual([]);
		expect(port()).toBeUndefined();

		want(chat);
		expect((await composer()).held).toBeUndefined();
		expect(says()).toEqual({ held: undefined, unread: undefined, inDure: undefined, sending: false, failure: undefined });
		expect(port()?.row).toBe(chat.row);
		expect(mocks.leases).toEqual([chat.draft.interactionSessionId]);
		expect(view.container.innerHTML).toBe("");

		// The box closed: it is gone with its hold on the session.
		act(() => useQuickPrompt.getState().want(undefined));
		expect(port()).toBeUndefined();
		expect(mocks.leases).toEqual([]);

		// Open again, then another is chosen: gone again.
		want(chat);
		await composer();
		expect(mocks.leases).toEqual([chat.draft.interactionSessionId]);
		act(() => useQuickPrompt.getState().want({ ...quickChatPromptAgent(chat.agent, chat.agent.interactionProfile as never, true), row: "local\nother", agentId: "other" }));
		expect(port()).toBeUndefined();
		expect(mocks.leases).toEqual([]);
	});

	it("shows the draft Work's composer shows and sends it by that composer's send, once, through the window's one session", async () => {
		const { chat, deliverInput, delivered } = stage();
		// Work's column for the agent, with its composer on screen.
		render(
			<TooltipProvider>
				<WorkConversation agent={chat.agent} />
			</TooltipProvider>,
		);
		want(chat);
		const { submit } = await composer();
		const field = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: t("agents.chat.composerLabel") });
		write(chat, "Ship it");
		await waitFor(() => expect(field().value).toBe("Ship it"));

		expect(await sendBy(submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(delivered()).toContain("Ship it");
		// The one draft is cleared for every surface, and nothing is left to send.
		expect(draftText(chat)).toBe("");
		await waitFor(() => expect(field().value).toBe(""));
		expect(await sendBy(submit)).toBeUndefined();
		expect(deliverInput).toHaveBeenCalledOnce();
	});

	it("says nothing of Send until the session has said, takes no Send meanwhile, and opens by itself", async () => {
		const chat = chatAgent();
		const page = chat.page();
		let open: () => void = () => {};
		const opened = new Promise<void>((resolve) => {
			open = resolve;
		});
		const { deliverInput } = backend(chat, page, {
			inspect: async () => {
				await opened;
				return { backend: routeAuthority.backend, routeAuthority, binding: page.binding };
			},
		});
		useStore.setState({ agents: [chat.agent], projects: [project] });
		render(<QuickMessagePromptSender />);
		want(chat);
		await waitFor(() => expect(port()).toBeDefined());
		await settle();
		// Nothing says yet whether it takes a message: the host keeps a Send
		// asked for now until it does (quickMessageHost.ts).
		expect(says()).toMatchObject({ held: "", unread: true, inDure: undefined, sending: false });
		write(chat, "Typed as the box came up");
		expect(await sendBy((port() as QuickPromptPort).submit)).toBeUndefined();

		await act(async () => open());
		expect((await composer()).held).toBeUndefined();
		// The Send it refused is over: nothing went by itself.
		await settle();
		expect(deliverInput).not.toHaveBeenCalled();
		expect(draftText(chat)).toBe("Typed as the box came up");
	});

	it("says in the conversation's words that it connects again, with Send off, and opens by itself once it has", async () => {
		const chat = chatAgent();
		const page = chat.page();
		let refused = 1;
		const { deliverInput } = backend(chat, page, {
			inspect: async () => {
				if (refused > 0) {
					refused -= 1;
					throw new Error("backend_unreachable");
				}
				return { backend: routeAuthority.backend, routeAuthority, binding: page.binding };
			},
		});
		useStore.setState({ agents: [chat.agent], projects: [project] });
		render(<QuickMessagePromptSender />);
		want(chat);
		await waitFor(() => expect(says()).toMatchObject({ held: t("agents.chat.reconnecting"), inDure: undefined }));
		write(chat, "Ship it");
		expect(await sendBy((port() as QuickPromptPort).submit)).toBeUndefined();
		// The session tries again by itself.
		await waitFor(() => expect(says().held).toBeUndefined(), { timeout: 3_000 });
		expect(deliverInput).not.toHaveBeenCalled();
		expect(draftText(chat)).toBe("Ship it");
	});

	it("says that this computer's backend updates its data while that keeps the conversation from loading", async () => {
		const chat = chatAgent();
		const page = chat.page();
		backend(chat, page, { inspect: () => new Promise(() => {}) });
		usePreviousBackendStore.setState({ shown: { ...usePreviousBackendStore.getState().shown, updatingData: true } });
		useStore.setState({ agents: [chat.agent], projects: [project] });
		render(<QuickMessagePromptSender />);
		want(chat);
		await waitFor(() => expect(says()).toMatchObject({ held: t("common.backend.updatingData"), unread: undefined }));
	});

	it("stays chosen with Send off, why, and the way to Dure, for a conversation that did not load", async () => {
		const chat = chatAgent();
		const { deliverInput, calls } = backend(chat, chat.page(), {
			inspect: async () => {
				throw new DureBackendRequestError("agent_conversation_missing", "This conversation is not on the backend.", {
					kind: "operation",
					disposition: "terminal",
				});
			},
		});
		useStore.setState({ agents: [chat.agent], projects: [project] });
		render(<QuickMessagePromptSender />);
		want(chat);
		await waitFor(() => expect(says()).toMatchObject({ held: "", inDure: "This conversation is not on the backend." }));
		expect(says().unread).toBeUndefined();
		write(chat, "Ship it");
		expect(await sendBy((port() as QuickPromptPort).submit)).toBeUndefined();
		expect(deliverInput).not.toHaveBeenCalled();
		expect(draftText(chat)).toBe("Ship it");
		// Retry is Dure's: the sender asks the backend nothing more.
		const asked = calls.length;
		await settle();
		expect(calls).toHaveLength(asked);
	});

	it("leaves Send on while the agent waits for an approval, beside what it waits for, and the session takes what is sent", async () => {
		const { chat, deliverInput, delivered, changed } = stage((chat) => ({
			activeTurn: { turnId: "turn-1", clientMessageId: "message-1" },
			pendingRequests: [pending(chat, "permission", { presentation: { title: "Read file" }, toolName: "Read" })],
		}));
		deliverInput.mockResolvedValue("steered" as never);
		want(chat);
		await composer();
		// The card's heading is the title alone; with no card, the line says
		// first that a permission is required.
		expect(says()).toMatchObject({
			held: undefined,
			inDure: `${t("agents.chat.permissionRequired")} · Read file`,
			sending: false,
		});
		// Work answers it: the way to Dure leads to the agent's row there.
		expect(port()?.inDurePane).toBeUndefined();
		write(chat, "Use the other file");
		expect(await sendBy((port() as QuickPromptPort).submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(delivered()).toContain("Use the other file");
		// A question it asks instead, in its card's own heading; then nothing.
		await changed({ pendingRequests: [pending(chat, "question", { toolName: "AskUserQuestion", input: { questions: [] } })] });
		await waitFor(() => expect(says().inDure).toBe(t("agents.chat.questionRequired")));
		await changed({ pendingRequests: [], activeTurn: null });
		await waitFor(() => expect(says().inDure).toBeUndefined());
		expect(says().held).toBeUndefined();
	});

	it("sends during a running turn as the session steers or queues it", async () => {
		const { chat, deliverInput } = stage(() => ({ activeTurn: { turnId: "turn-1", clientMessageId: "message-1" } }));
		deliverInput.mockResolvedValue("queued" as never);
		want(chat);
		await composer();
		expect(says()).toMatchObject({ held: undefined, inDure: undefined, sending: false });
		write(chat, "And the tests");
		expect(await sendBy((port() as QuickPromptPort).submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(draftText(chat)).toBe("");
	});

	it("sends to a Chat that ended, and says why with the way to Dure only once the backend refused to start it", async () => {
		const { chat, deliverInput, changed } = stage();
		want(chat);
		await composer();
		write(chat, "Ship it");
		expect(says().held).toBeUndefined();
		const page = chat.page();
		await changed(withRows(page, exitRow(2)));
		expect(says().held).toBeUndefined();
		expect(says().inDure).toBeUndefined();
		deliverInput.mockRejectedValueOnce(
			new DureBackendRequestError(
				"agent_conversation_runtime_unavailable",
				"agent_conversation_runtime_unavailable",
				{ kind: "operation", disposition: "terminal" },
			),
		);
		expect(await sendBy((port() as QuickPromptPort).submit)).toBe("failed");
		expect(deliverInput).toHaveBeenCalledOnce();
		await waitFor(() => expect(says()).toMatchObject({ inDure: t("agents.chat.providerExited"), sending: false }));
		expect(port()?.inDurePane).toBeUndefined();
		expect(port()?.row).toBe(chat.row);
		// What is written stays as the draft, for Resume in Dure.
		expect(draftText(chat)).toBe("Ship it");
	});

	it("keeps a message the cloud was not given, says why, and sends it at the next Send", async () => {
		const { chat, deliverInput } = stage();
		want(chat);
		const { submit } = await composer();
		const text = "Write to kim@example.com";
		write(chat, text);
		deliverInput.mockRejectedValueOnce(
			dureBackendInvokeFailure(privateDetailRefusal(), "transport", "common.failed"),
		);
		expect(await sendBy(submit)).toBe("failed");
		await waitFor(() =>
			expect(says()).toMatchObject({
				held: undefined,
				failure: { message: privateRefusalMessage({ kinds: ["email"] }) },
			}),
		);
		expect(draftText(chat)).toBe(text);
		expect(await sendBy((port() as QuickPromptPort).submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledTimes(2);
		expect(says().failure).toBeUndefined();
	});

	it("stays chosen with Send off, what the session says of it and the way to Dure, for a send it keeps unconfirmed", async () => {
		const { chat, deliverInput } = stage();
		// The backend's answer names no delivery.
		deliverInput.mockResolvedValue("lost" as never);
		want(chat);
		const { submit } = await composer();
		write(chat, "Ship it");
		expect(await sendBy(submit)).toBe("unconfirmed");
		await waitFor(() =>
			expect(says()).toMatchObject({ held: "", inDure: t("ipc.agentConversation.deliveryUnconfirmed"), sending: false }),
		);
		// The session keeps that send for Retry or Edit in Dure, and takes no
		// other until then.
		expect(draftText(chat)).toBe("");
		write(chat, "Another");
		expect(await sendBy(submit)).toBeUndefined();
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(draftText(chat)).toBe("Another");
	});

	it("names the one of Dure's own commands a draft asks for, sends nothing, and never calls it unknown", async () => {
		const { chat, deliverInput } = stage((chat) => withRows(chat.page(), commandsRow(2)));
		want(chat);
		const { submit } = await composer();
		for (const command of ["/clear", "/model"]) {
			// Said as it is typed, before any Send.
			write(chat, command);
			expect(says()).toMatchObject({
				held: "",
				inDure: t("app.quickMessage.commandInDure", { command }),
				failure: undefined,
			});
			// Only the agent's pane runs it: the way to Dure leads there.
			expect(port()?.inDurePane).toBe(true);
			expect(await sendBy(submit)).toBeUndefined();
			expect(deliverInput).not.toHaveBeenCalled();
			expect(draftText(chat)).toBe(command);
			// Not the composer's "Unknown command" for a surface without it.
			expect(says().failure).toBeUndefined();
		}
		// Other words: Send is back by itself.
		write(chat, "clear the cache");
		expect(says()).toMatchObject({ held: undefined, inDure: undefined });
		expect(port()?.inDurePane).toBeUndefined();
		expect(await sendBy(submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledOnce();
	});

	it("says of a message of Work's that is being edited what the composer heads it with, takes its slash for the person's text as the composer does, and sends it by the composer's own send", async () => {
		const [{ prompt }] = workMessages.messages;
		const words = openWorkMessage(prompt)?.words ?? "";
		const { chat, deliverInput, delivered } = stage((chat) => withRows(chat.page(), commandsRow(2)));
		want(chat);
		const { submit } = await composer();
		// Taken back from the agent's queue into its composer, in Dure.
		const workMessage = { clientMessageId: "team-mention-0123456789abcdef0123456789abcdef", input: prompt };
		act(() => {
			useStore.getState().updateChatDraft(chat.draft, () => ({ text: words, attachments: [], workMessage }));
			port()?.edited();
		});
		expect(words).not.toBe("");
		expect(draftText(chat)).toBe(words);
		// Send stays on, beside the composer's heading and the way to Dure,
		// which shows the rest of that message.
		expect(says()).toMatchObject({ held: undefined, inDure: t("agents.chat.editingWorkMessage") });
		expect(port()?.inDurePane).toBeUndefined();
		// A slash there names no command of Dure's.
		act(() => {
			useStore.getState().updateChatDraft(chat.draft, (draft) => ({ ...draft, text: "/clear the cache first" }));
			port()?.edited();
		});
		expect(says()).toMatchObject({ held: undefined, inDure: t("agents.chat.editingWorkMessage") });
		expect(port()?.heldForWords).toBeUndefined();
		expect(await sendBy(submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(delivered()).toContain("/clear the cache first");
		// Sent, the draft is no message of Work's any more.
		expect(draftText(chat)).toBe("");
		expect(says().inDure).toBeUndefined();
	});

	it("passes a provider's command as the composer does, and says the composer's own notice for one that did not run", async () => {
		const { chat, deliverInput, delivered, changed } = stage((chat) => withRows(chat.page(), commandsRow(2)));
		want(chat);
		const { submit } = await composer();
		write(chat, "/compact keep the plan");
		expect(says()).toMatchObject({ held: undefined, inDure: undefined });
		expect(await sendBy(submit)).toBe("sent");
		expect(delivered()).toContain("/compact keep the plan");

		// One the provider does not list is never sent as words.
		write(chat, "/nope");
		expect(await sendBy(submit)).toBeUndefined();
		expect(says()).toMatchObject({ held: undefined, failure: { message: t("agents.chat.commandUnknown", { name: "nope" }) } });
		expect(draftText(chat)).toBe("/nope");
		// The person changes the draft: what was said of it is over.
		write(chat, "/nop");
		expect(says().failure).toBeUndefined();

		// A provider's command is not steered into a running turn.
		await changed({ activeTurn: { turnId: "turn-2", clientMessageId: "message-2" } });
		write(chat, "/compact");
		expect(await sendBy(submit)).toBeUndefined();
		expect(says().failure).toEqual({ message: t("agents.chat.commandBusy", { name: "compact" }) });
		expect(deliverInput).toHaveBeenCalledOnce();
	});

	it("saves a message's files where the agent runs, as the composer does, and sends them once with it", async () => {
		const { chat, deliverInput, delivered } = stage();
		want(chat);
		const { submit } = await composer();
		write(chat, "Read this", [{ fileName: "notes.txt", dataB64: "QUJD" }]);
		expect(await sendBy(submit)).toBe("sent");
		expect(mocks.saveFiles).toHaveBeenCalledOnce();
		expect(mocks.saveFiles).toHaveBeenCalledWith({ kind: "this_computer" }, chat.draft.interactionSessionId, [
			{ fileName: "notes.txt", dataB64: "QUJD" },
		]);
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(delivered()).toContain("/saved/notes.txt");
		expect(useStore.getState().chatDrafts[chat.agent.id]).toBeUndefined();
	});

	it("says what the composer says of files that could not be saved, and keeps the draft with them", async () => {
		mocks.saveFiles.mockRejectedValue(new Error("The disk is full."));
		const warned = vi.spyOn(console, "warn").mockImplementation(() => {});
		const { chat, deliverInput } = stage();
		want(chat);
		const { submit } = await composer();
		write(chat, "Read this", [{ fileName: "notes.txt", dataB64: "QUJD" }]);
		expect(await sendBy(submit)).toBe("failed");
		expect(says()).toMatchObject({ held: undefined, failure: { message: "The disk is full." } });
		expect(deliverInput).not.toHaveBeenCalled();
		expect(draftText(chat)).toBe("Read this");
		expect(warned).toHaveBeenCalledOnce();
	});

	it("is as in Work for a cloud conversation: written to, with no files", async () => {
		const { chat, deliverInput } = stage(() => ({ place: { kind: "cloud" } as never }), "codex");
		want(chat);
		const { submit } = await composer();
		expect(says().held).toBeUndefined();
		// A file the draft has is not sent: the composer says a cloud takes none.
		write(chat, "Read this", [{ fileName: "notes.txt", dataB64: "QUJD" }]);
		expect(await sendBy(submit)).toBeUndefined();
		expect(says().failure).toEqual({ message: t("agents.chat.attachmentUnavailable") });
		expect(mocks.saveFiles).not.toHaveBeenCalled();
		expect(deliverInput).not.toHaveBeenCalled();
		write(chat, "Ship it");
		expect(await sendBy(submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledOnce();
	});

	it("is closed in Work's words for a cloud conversation whose thread is lost", async () => {
		// Its thread in the cloud is gone, with no turn running.
		const { chat, deliverInput } = stage(
			(chat) => ({ place: { kind: "cloud" } as never, binding: { ...chat.page().binding, providerConversationRef: null } }),
			"codex",
		);
		want(chat);
		const reviewIn = cloudProvider("codex")?.reviewIn as string;
		expect(reviewIn).toBeTruthy();
		await waitFor(() => expect(says().held).toBe(t("work.cloud.notResumable", { provider: reviewIn })));
		expect(says().inDure).toBeUndefined();
		write(chat, "Ship it");
		expect(await sendBy((port() as QuickPromptPort).submit)).toBeUndefined();
		expect(deliverInput).not.toHaveBeenCalled();
		expect(draftText(chat)).toBe("Ship it");
	});

	it("holds Send in the composer's words while a pick on the agent's pane waits for the backend", async () => {
		mocks.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, switching: true }));
		const { chat, deliverInput } = stage();
		want(chat);
		await waitFor(() => expect(says().held).toBe(t("agents.chat.switching")));
		write(chat, "Ship it");
		expect(await sendBy((port() as QuickPromptPort).submit)).toBeUndefined();
		expect(deliverInput).not.toHaveBeenCalled();
		// The backend answered: Send is back by itself, and nothing went.
		mocks.launch.mockReturnValue(undefined);
		write(chat, "Ship it now");
		await waitFor(() => expect(says().held).toBeUndefined());
		expect(deliverInput).not.toHaveBeenCalled();
	});

	it("says and sends the same while the main window is hidden", async () => {
		const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
		const { chat, deliverInput } = stage();
		want(chat);
		const { submit } = await composer();
		write(chat, "Ship it");
		expect(await sendBy(submit)).toBe("sent");
		expect(deliverInput).toHaveBeenCalledOnce();
		// What only Dure can do is told there too.
		deliverInput.mockResolvedValueOnce("lost" as never);
		write(chat, "Again");
		expect(await sendBy(submit)).toBe("unconfirmed");
		await waitFor(() =>
			expect(says()).toMatchObject({ held: "", inDure: t("ipc.agentConversation.deliveryUnconfirmed") }),
		);
		visibility.mockRestore();
	});

	it("sends what the box asks this window's host for, by the composer's own send, and the box hides only once the session took it", async () => {
		const { chat, deliverInput, delivered } = stage();
		const host = hostOver(chat);
		await host.tell({ kind: "opened", opening: 1 });
		await host.tell({ kind: "choose", seq: 1, id: chat.row });
		await composer();
		await waitFor(() => expect(host.last()).toMatchObject({ chosen: chat.row, draft: { body: "", sending: false } }));
		expect(host.last()?.draft).not.toHaveProperty("held");
		// One of Dure's own commands, typed and entered at once: the host asks,
		// and the composer sends none.
		await host.tell({ kind: "send", seq: 2, to: chat.row, body: "/clear" });
		await waitFor(() =>
			expect(host.last()?.draft).toMatchObject({
				body: "/clear",
				sending: false,
				held: "",
				inDure: t("app.quickMessage.commandInDure", { command: "/clear" }),
			}),
		);
		expect(host.last()?.draft).not.toHaveProperty("failure");
		expect(deliverInput).not.toHaveBeenCalled();
		expect(host.hide).not.toHaveBeenCalled();
		// Other words: Send comes back by itself, as the box is told.
		await host.tell({ kind: "write", seq: 3, to: chat.row, body: "Ship it" });
		await waitFor(() => expect(host.last()?.draft).toMatchObject({ body: "Ship it", sending: false }));
		expect(host.last()?.draft).not.toHaveProperty("held");
		expect(host.last()?.draft).not.toHaveProperty("inDure");
		// Sent once, and the box hides.
		await host.tell({ kind: "send", seq: 4, to: chat.row, body: "Ship it" });
		await waitFor(() => expect(host.hide).toHaveBeenCalledOnce());
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(delivered()).toContain("Ship it");
		expect(draftText(chat)).toBe("");
	});

	it("sends at once the words the box enters in place of one of Dure's own commands, and none where they name another", async () => {
		const { chat, deliverInput, delivered } = stage();
		const host = hostOver(chat);
		await host.tell({ kind: "opened", opening: 1 });
		await host.tell({ kind: "choose", seq: 1, id: chat.row });
		await composer();
		await host.tell({ kind: "write", seq: 2, to: chat.row, body: "/clear" });
		await waitFor(() =>
			expect(host.last()?.draft).toMatchObject({ body: "/clear", held: "", heldForWords: "/clear" }),
		);
		// Another of them, entered in its place: the composer is asked for the
		// words the Send brought, and sends none of them either.
		await host.tell({ kind: "send", seq: 3, to: chat.row, body: "/model" });
		await waitFor(() =>
			expect(host.last()?.draft).toMatchObject({
				body: "/model",
				sending: false,
				held: "",
				heldForWords: "/model",
				inDure: t("app.quickMessage.commandInDure", { command: "/model" }),
			}),
		);
		expect(deliverInput).not.toHaveBeenCalled();
		expect(host.hide).not.toHaveBeenCalled();
		// Words, entered before this window heard of them: sent once, by the
		// first Enter, and the box hides.
		await host.tell({ kind: "send", seq: 4, to: chat.row, body: "Ship it" });
		await waitFor(() => expect(host.hide).toHaveBeenCalledOnce());
		expect(deliverInput).toHaveBeenCalledOnce();
		expect(delivered()).toContain("Ship it");
		expect(draftText(chat)).toBe("");
	});

	it("keeps the words its composer returns to the draft once the provider exited, though words the box typed before were on their way", async () => {
		const { chat, deliverInput, changed } = stage();
		// The backend's answer names no delivery: the session keeps the send.
		deliverInput.mockResolvedValue("lost" as never);
		const host = hostOver(chat);
		await host.tell({ kind: "opened", opening: 1 });
		await host.tell({ kind: "choose", seq: 1, id: chat.row });
		await composer();
		await host.tell({ kind: "send", seq: 2, to: chat.row, body: "Ship it" });
		await waitFor(() =>
			expect(host.last()?.draft).toMatchObject({
				body: "",
				held: "",
				inDure: t("ipc.agentConversation.deliveryUnconfirmed"),
			}),
		);
		expect(host.hide).not.toHaveBeenCalled();
		// The box shows an empty field, and the person types in it.
		const typedOn = host.last()?.rev ?? 0;
		// The provider exits: the composer returns the kept send to the draft,
		// and the session keeps it nowhere else from then.
		await changed(withRows(chat.page(), exitRow(2)));
		await waitFor(() => expect(draftText(chat)).toBe("Ship it"));
		// The box's words, typed before it was told, reach this window now.
		await host.tell({ kind: "write", seq: 3, to: chat.row, body: "typed" }, typedOn);
		expect(draftText(chat)).toBe("Ship it");
		await waitFor(() =>
			expect(host.last()).toMatchObject({
				draft: { body: "Ship it", sending: false },
				applied: { from: "box-1", seq: 3 },
			}),
		);
		// It can go again: the backend starts the Chat for it.
		expect(host.last()?.draft).not.toHaveProperty("held");
	});

	// Nothing the composer's send runs marks an agent read today. This guards
	// against a later addition, by the function the agent's pane acknowledges
	// with (useAgentPaneAttentionAck) and by the marks themselves.
	it("marks nothing read", async () => {
		// A window in front on the Spaces deck, where a pane that showed the
		// agent would read it (useAgentPaneAttentionAck).
		vi.spyOn(document, "hasFocus").mockReturnValue(true);
		useWindowSidebarStore.getState().setTab("spaces");
		const { chat } = stage();
		useAgentAttention.setState({
			turns: { [chat.agent.id]: { terminalEpoch: "epoch-one", completed: 2 } },
			watchedFinishes: { [chat.agent.id]: "epoch-one" },
		});
		expect(isAgentUnread(useAgentAttention.getState(), chat.agent.id)).toBe(true);
		const marks = useAgentAttention.getState().readMarks;
		const ack = vi.spyOn(useAgentAttention.getState(), "ack");
		want(chat);
		const { submit } = await composer();
		write(chat, "Ship it");
		expect(await sendBy(submit)).toBe("sent");
		await settle();
		expect(ack).not.toHaveBeenCalled();
		expect(useAgentAttention.getState().readMarks).toBe(marks);
		expect(isAgentUnread(useAgentAttention.getState(), chat.agent.id)).toBe(true);
	});

	// Nothing it runs says a view today either. This guards against a later
	// addition, by the function every window says what it shows with
	// (chatViews.ts), by Work's choice of conversation, and by the layout no
	// pane of the agent is added to.
	it("does not count as the person viewing the conversation", async () => {
		const said = vi.spyOn(windowChatViews, "said");
		const { chat, view } = stage();
		const panes = useStore.getState().layouts;
		const inWork = useWorkConversationStore.getState().selected;
		want(chat);
		const { submit } = await composer();
		write(chat, "Ship it");
		expect(await sendBy(submit)).toBe("sent");
		await settle();
		expect(said).not.toHaveBeenCalled();
		expect(useStore.getState().layouts).toBe(panes);
		expect(useWorkConversationStore.getState().selected).toBe(inWork);
		expect(view.container.innerHTML).toBe("");
	});

	it("mounts no transcript", async () => {
		const { chat, view } = stage((chat) => ({
			pendingRequests: [pending(chat, "permission", { toolName: "Bash" })],
			activeTurn: { turnId: "turn-1", clientMessageId: "message-1" },
		}));
		want(chat);
		const { submit } = await composer();
		write(chat, "Ship it");
		expect(await sendBy(submit)).toBe("sent");
		await settle();
		expect(mocks.transcript).not.toHaveBeenCalled();
		expect(view.container.innerHTML).toBe("");
		// Work's column draws one: the same watch sees it.
		render(
			<TooltipProvider>
				<WorkConversation agent={chat.agent} />
			</TooltipProvider>,
		);
		expect(mocks.transcript).toHaveBeenCalled();
	});

	it("asks the backend nothing that opening Work's column for the agent does not ask, and nothing at all beside that column", async () => {
		const count = (calls: readonly string[]) => {
			const counted: Record<string, number> = {};
			for (const method of calls) counted[method] = (counted[method] ?? 0) + 1;
			return counted;
		};
		// Work's column for the agent, alone.
		const first = stage();
		const column = render(
			<TooltipProvider>
				<WorkConversation agent={first.chat.agent} />
			</TooltipProvider>,
		);
		await waitFor(() => expect(first.calls).toContain("subscribe"));
		await settle();
		const columnAsked = count(first.calls);
		// The box opens on the same agent beside it: the window's one session
		// serves both, and nothing more is asked.
		want(first.chat);
		await composer();
		await settle();
		expect(count(first.calls)).toEqual(columnAsked);
		column.unmount();
		act(() => useQuickPrompt.getState().want(undefined));

		// The box alone, on another agent: no more of anything than the column.
		const second = chatAgent();
		const alone = backend(second, second.page());
		useStore.setState({ agents: [second.agent], projects: [project] });
		want(second);
		await composer();
		await settle();
		const senderAsked = count(alone.calls);
		expect(Object.keys(senderAsked).length).toBeGreaterThan(0);
		for (const [method, times] of Object.entries(senderAsked)) {
			expect({ [method]: times <= (columnAsked[method] ?? 0) }).toEqual({ [method]: true });
		}
	});
});
