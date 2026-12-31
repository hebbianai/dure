// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChatComposerSend } from "@/components/agents/chat/useChatComposerSend";
import { AgentChatSessionController } from "@/lib/agents/chat/agentChatSessionController";
import { openWorkMessage } from "@/lib/agents/attachmentPrompt";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { CHAT_ATTACHMENTS_UNAVAILABLE } from "@/lib/agents/chat/chatAttachmentTarget";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import { saveChatAttachments } from "@/lib/ipc";
import type { AgentConversationInvalidationV1 } from "@/lib/ipc/dureAgentConversation";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { track } from "@/lib/ipc/telemetry";
import { useStore } from "@/store";
import {
	conversationClientFixture,
	memorySubmissionStore,
} from "@/test/agentConversationClientFixture";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { pastedPictureLater } from "@/test/webkitPaste";
import workMessages from "../../../../crates/dure-app/testdata/work-message-v1.json";

vi.mock("@/lib/ipc", () => ({
	saveChatAttachments: vi.fn(async () => ["/saved/image.png"]),
}));
vi.mock("@/lib/ipc/telemetry", async (original) => ({
	...(await original<typeof import("@/lib/ipc/telemetry")>()),
	track: vi.fn(),
}));

type Options = Parameters<typeof useChatComposerSend>[0];
type Send = ReturnType<typeof useChatComposerSend>;
type Sent = Awaited<ReturnType<Send["submit"]>>;

const PICTURE: DroppedFilePayload = { fileName: "image.png", dataB64: "QUJD" };
/** Whose draft the fixture's session composes. */
const IDENTITY = chatComposerSessionFixture("claude").draftIdentity;

function Probe({ options, capture }: { options: Options; capture: (send: Send) => void }) {
	const current = useChatComposerSend(options);
	capture(current);
	return <textarea {...current.attachmentInput} />;
}

/** The hook as a part that draws nothing but a field runs it: the field
 * only takes what is pasted on it. */
function mount(options: Partial<Options> = {}) {
	const initial: Options = {
		session: chatComposerSessionFixture("claude"),
		disabled: false,
		...options,
	};
	let current!: Send;
	const capture = (send: Send) => { current = send; };
	const view = render(<Probe options={initial} capture={capture} />);
	return {
		session: initial.session,
		get send() {
			return current;
		},
		rerender: (next: Partial<Options>) =>
			view.rerender(<Probe options={{ ...initial, ...next }} capture={capture} />),
	};
}

function writeDraft(text: string, attachments: DroppedFilePayload[] = []) {
	act(() =>
		useStore.getState().updateChatDraft(IDENTITY, () => ({ text, attachments })),
	);
}

/** One Send, and what it said once it was over. */
async function submit(mounted: { send: Send }, override?: string) {
	const said: Sent[] = [];
	await act(async () => {
		said.push(await mounted.send.submit(override));
	});
	expect(said).toHaveLength(1);
	return said[0];
}

/** A Send that is left on its way, and the promise of what it says: held in
 * an object, as returning the promise itself would wait for the send. */
async function startSubmit(mounted: { send: Send }) {
	let over!: Promise<Sent>;
	await act(async () => {
		over = mounted.send.submit();
		await Promise.resolve();
	});
	return { over };
}

function sessionLifecycleRow(
	sequence: number,
	state: "session_ready" | "session_exited",
	detail: string | null,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `lifecycle-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			createdAtMs: sequence,
			body: { type: "lifecycle", state, detail },
		},
	};
}

/** A session view whose timeline ends with its provider's exit. */
function exitedSession() {
	const value = chatComposerSessionFixture("claude");
	value.page!.rows = [
		...value.page!.rows,
		sessionLifecycleRow(2, "session_exited", '{"code":143,"signal":null}'),
	];
	value.page!.finalCursor = { epoch: "timeline-1", sequence: 2 };
	return value;
}

/** Starts a move of the agent's draft to another window, which holds it. */
function beginDraftMove(session: AgentChatSessionView) {
	const drafts = useStore.getState().chatDrafts[session.draftIdentity.agentId];
	act(() =>
		useStore.getState().applyChatDraftMove({
			action: "begin",
			expected: drafts,
			packet: {
				drafts,
				transfer: {
					id: "move",
					digest: `sha256:${"0".repeat(64)}`,
					target: {
						identity: session.draftIdentity,
						sessionId: "runtime",
						projectId: "project",
						provider: "claude",
						worktreePath: "/repo",
						project: undefined,
					},
					source: {
						schemaVersion: 1,
						desktopId: "source",
						dockviewId: "dock-1",
						windowLabel: "main",
						windowGeneration: "boot-1",
						paneId: "agent:agent-1",
					},
					destination: {
						schemaVersion: 1,
						desktopId: "target",
						dockviewId: "dock-2",
						windowLabel: "peer",
						windowGeneration: "boot-2",
					},
				},
			},
		}),
	);
}

beforeEach(() => {
	vi.mocked(track).mockClear();
	vi.mocked(saveChatAttachments).mockClear();
});
afterEach(() => {
	cleanup();
	useStore.setState({
		chatDrafts: {},
		chatDraftMoves: {},
		chatDraftEpochs: {},
		chatDraftMoveReceipts: {},
	});
});

describe("useChatComposerSend results", () => {
	it("says sent once the session took the message, and takes it from the draft", async () => {
		const mounted = mount();
		writeDraft("hello");

		expect(await submit(mounted)).toBe("sent");

		expect(mounted.session.send).toHaveBeenCalledExactlyOnceWith(
			"hello",
			expect.any(Function),
		);
		expect(mounted.send.draft).toBe("");
		expect(track).toHaveBeenCalledExactlyOnceWith("message_sent", {
			provider: "claude",
		});
	});

	it("says failed when the session gave the message back, and returns it to the draft with the reason", async () => {
		const session = chatComposerSessionFixture("claude");
		session.send = vi.fn(async (input, restore) => {
			const error = new Error("Delivery response lost");
			restore?.(input, error);
			throw error;
		});
		const mounted = mount({ session });
		writeDraft("hello");

		expect(await submit(mounted)).toBe("failed");

		expect(mounted.send.draft).toBe("hello");
		expect(mounted.send.attachmentError).toEqual({
			message: "Delivery response lost",
		});
		expect(track).not.toHaveBeenCalled();
	});

	it("says unconfirmed when the session rejected the send and kept the message", async () => {
		const session = chatComposerSessionFixture("claude");
		session.send = vi.fn(async () => {
			throw new Error("agent_conversation_turn_unconfirmed");
		});
		const mounted = mount({ session });
		writeDraft("hello");

		expect(await submit(mounted)).toBe("unconfirmed");

		// The session offers it as Retry or Edit: the draft does not get it back.
		expect(mounted.send.draft).toBe("");
		expect(mounted.send.attachmentError).toBeNull();
		expect(track).not.toHaveBeenCalled();
	});

	it("says failed when the message's files could not be saved, and keeps the draft", async () => {
		vi.mocked(saveChatAttachments).mockRejectedValueOnce(new Error("disk full"));
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		const mounted = mount();
		writeDraft("look at this", [PICTURE]);

		expect(await submit(mounted)).toBe("failed");

		expect(warn).toHaveBeenCalledWith(
			"[chat] attachments not saved",
			expect.any(Error),
		);
		warn.mockRestore();
		expect(mounted.session.send).not.toHaveBeenCalled();
		expect(mounted.send.draft).toBe("look at this");
		expect(mounted.send.attachments).toEqual([PICTURE]);
		expect(mounted.send.attachmentError).not.toBeNull();
	});

	it("sends the message with its files saved where the agent runs", async () => {
		const mounted = mount();
		writeDraft("look at this", [PICTURE]);

		expect(await submit(mounted)).toBe("sent");

		expect(saveChatAttachments).toHaveBeenCalledExactlyOnceWith("interaction-1", [
			PICTURE,
		]);
		expect(vi.mocked(mounted.session.send).mock.calls[0]?.[0]).toBe(
			"look at this\n\nRead the attached image 1 before starting: /saved/image.png",
		);
		expect(mounted.send.attachments).toEqual([]);
	});
});

describe("useChatComposerSend results from the session's own send", () => {
	it("says unconfirmed for a send the session retains as Retry or Edit", async () => {
		const base = chatComposerSessionFixture("claude");
		const page: AgentTimelinePageV1 = {
			...base.page!,
			liveText: [],
			rows: [sessionLifecycleRow(1, "session_ready", null)],
		};
		const client = conversationClientFixture(() => page, {
			// The provider process is gone; the host refuses the turn.
			startTurn: vi.fn(async () => {
				throw new DureBackendRequestError(
					"agent_conversation_provider_failed",
					"remote_query_exited",
					{ kind: "operation", disposition: "terminal" },
				);
			}),
		});
		const { store, stored } = memorySubmissionStore();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client,
			submissionStore: store,
		});
		controller.start();
		try {
			await vi.waitFor(() =>
				expect(controller.getSnapshot().phase).toBe("ready"),
			);
			const mounted = mount({
				session: {
					...base,
					...controller.getSnapshot(),
					send: (input, restore) => controller.send(input, restore),
				},
			});
			writeDraft("hello");

			expect(await submit(mounted)).toBe("unconfirmed");

			expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
			expect(stored.size).toBe(1);
			expect(mounted.send.draft).toBe("");
		} finally {
			controller.stop();
		}
	});

	it("says failed for a steer the session neither delivered nor retained", async () => {
		const base = chatComposerSessionFixture("codex");
		const page: AgentTimelinePageV1 = { ...base.page!, liveText: [] };
		page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		const client = conversationClientFixture(() => page, {
			startTurn: vi.fn(async () => "accepted" as const),
			steerTurn: vi.fn(async () => {
				throw new Error("Delivery response lost");
			}),
		});
		const controller = new AgentChatSessionController({
			agentId: page.binding.agentId,
			interactionSessionId: page.binding.interactionSessionId,
			client,
		});
		controller.start();
		await act(async () => {});
		try {
			base.activeTurn = page.activeTurn;
			base.send = (input, restore) => controller.send(input, restore);
			const mounted = mount({ session: base });
			writeDraft("change direction");

			expect(await submit(mounted)).toBe("failed");

			expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
			expect(mounted.send.draft).toBe("change direction");
			expect(mounted.send.attachmentError).toEqual({
				message: "Delivery response lost",
			});
			expect(client.steerTurn).toHaveBeenCalledTimes(1);
			expect(client.startTurn).not.toHaveBeenCalled();
		} finally {
			controller.stop();
		}
	});
});

describe("useChatComposerSend refusals", () => {
	const refused: [string, () => Partial<Options>][] = [
		["the surface closed the conversation", () => ({ disabled: true })],
		[
			"a pick waits for the backend's answer",
			() => ({ launchSelection: { presentation: { switching: true } } }),
		],
		[
			"the session keeps a send it could not confirm",
			() => {
				const session = chatComposerSessionFixture("claude");
				session.retryTurnAvailable = true;
				return { session };
			},
		],
		[
			"the session shows another conversation's binding",
			() => {
				const session = chatComposerSessionFixture("claude");
				session.page!.binding.interactionSessionId = "interaction-2";
				return { session };
			},
		],
		[
			"the session is not ready",
			() => {
				const session = chatComposerSessionFixture("claude");
				session.phase = "connecting";
				return { session };
			},
		],
		["the runtime is being replaced", () => ({ replacing: true })],
	];
	it.each(refused)("sends nothing and keeps the draft while %s", async (_name, options) => {
		const mounted = mount(options());
		writeDraft("hello");

		expect(await submit(mounted)).toBeUndefined();

		expect(mounted.session.send).not.toHaveBeenCalled();
		expect(mounted.send.draft).toBe("hello");
		expect(mounted.send.submissionInFlight).toBe(false);
	});

	it("sends nothing while nothing is written or attached", async () => {
		const mounted = mount();
		writeDraft("  \n");

		expect(await submit(mounted)).toBeUndefined();

		expect(mounted.session.send).not.toHaveBeenCalled();
		expect(mounted.send.gate.send).toEqual({ kind: "closed", reason: "empty" });
	});

	it("sends nothing and keeps the draft while the draft moves between windows", async () => {
		const mounted = mount();
		writeDraft("hello");
		beginDraftMove(mounted.session);

		expect(mounted.send.draftMoving).toBe(true);
		expect(await submit(mounted)).toBeUndefined();

		expect(mounted.session.send).not.toHaveBeenCalled();
	});

	it("takes no second send while one of its own is on its way, and says so while it is", async () => {
		const session = chatComposerSessionFixture("claude");
		let finish!: () => void;
		session.send = vi.fn(
			() =>
				new Promise<void>((resolve) => {
					finish = resolve;
				}),
		);
		const onSubmittingChange = vi.fn();
		const mounted = mount({ session, onSubmittingChange });
		writeDraft("hello");
		expect(mounted.send.gate).toEqual({
			input: { kind: "ready" },
			send: { kind: "ready" },
		});

		const { over: first } = await startSubmit(mounted);
		expect(mounted.send.submissionInFlight).toBe(true);
		expect(mounted.send.gate).toEqual({
			input: { kind: "closed", reason: "submitting" },
			send: { kind: "closed", reason: "submitting" },
		});
		expect(onSubmittingChange.mock.calls).toEqual([[true]]);

		expect(await submit(mounted, "again")).toBeUndefined();
		expect(session.send).toHaveBeenCalledTimes(1);

		await act(async () => {
			finish();
			await first;
		});
		expect(await first).toBe("sent");
		expect(mounted.send.submissionInFlight).toBe(false);
		expect(onSubmittingChange.mock.calls).toEqual([[true], [false]]);
	});

	it("waits for a pasted file that is still being read, then sends once", async () => {
		const later = pastedPictureLater();
		const mounted = mount();
		writeDraft("Describe");
		fireEvent.paste(screen.getByRole("textbox"), later.paste);

		expect(await submit(mounted)).toBeUndefined();
		expect(await submit(mounted)).toBeUndefined();
		expect(mounted.session.send).not.toHaveBeenCalled();

		await act(async () => {
			later.finish();
		});
		await vi.waitFor(() =>
			expect(mounted.session.send).toHaveBeenCalledTimes(1),
		);
		expect(mounted.session.send).toHaveBeenCalledWith(
			"Describe\n\nRead the attached image 1 before starting: /saved/image.png",
			expect.any(Function),
		);
	});

	it("keeps a command this conversation does not have in the draft, with the reason", async () => {
		const mounted = mount();
		writeDraft("/nope now");

		expect(await submit(mounted)).toBeUndefined();

		expect(mounted.session.send).not.toHaveBeenCalled();
		expect(mounted.send.draft).toBe("/nope now");
		expect(mounted.send.commandNotice).toBe(
			t("agents.chat.commandUnknown", { name: "nope" }),
		);
		act(() => mounted.send.dismissCommandNotice());
		expect(mounted.send.commandNotice).toBeNull();
	});

	it("has no /model or /clear where the surface gives neither", async () => {
		const mounted = mount();
		for (const name of ["model", "clear"]) {
			writeDraft(`/${name}`);
			expect(await submit(mounted)).toBeUndefined();
			expect(mounted.send.commandNotice).toBe(
				t("agents.chat.commandUnknown", { name }),
			);
		}
		expect(mounted.session.send).not.toHaveBeenCalled();
	});

	it("holds a command that waits for the turn while the session sends", async () => {
		const session = chatComposerSessionFixture("claude");
		session.sending = true;
		const onOpenModelPicker = vi.fn();
		const mounted = mount({ session, onOpenModelPicker });
		writeDraft("/model");

		expect(await submit(mounted)).toBeUndefined();

		expect(onOpenModelPicker).not.toHaveBeenCalled();
		expect(session.send).not.toHaveBeenCalled();
		expect(mounted.send.draft).toBe("/model");
		expect(mounted.send.commandNotice).toBe(
			t("agents.chat.commandBusy", { name: "model" }),
		);
	});

	it("runs Dure's own commands on the surface in place of a send, also once the provider has exited", async () => {
		const onOpenModelPicker = vi.fn();
		const onNewConversation = vi.fn();
		const mounted = mount({
			session: exitedSession(),
			onOpenModelPicker,
			onNewConversation,
		});

		writeDraft("/model");
		expect(await submit(mounted)).toBeUndefined();
		expect(onOpenModelPicker).toHaveBeenCalledOnce();
		expect(mounted.send.draft).toBe("");

		writeDraft("/clear");
		expect(await submit(mounted)).toBeUndefined();
		expect(onNewConversation).toHaveBeenCalledOnce();
		expect(mounted.send.draft).toBe("");

		expect(mounted.session.send).not.toHaveBeenCalled();
	});

	it("sends no files where the conversation takes none, and says so", async () => {
		const mounted = mount({ attachmentTarget: CHAT_ATTACHMENTS_UNAVAILABLE });
		writeDraft("look at this", [PICTURE]);

		expect(await submit(mounted)).toBeUndefined();

		expect(saveChatAttachments).not.toHaveBeenCalled();
		expect(mounted.session.send).not.toHaveBeenCalled();
		expect(mounted.send.draft).toBe("look at this");
		expect(mounted.send.attachmentError).toEqual({
			message: t("agents.chat.attachmentUnavailable"),
		});
	});

	const changedWhileSaving: [
		string,
		(session: AgentChatSessionView) => Partial<Options> | undefined,
	][] = [
		[
			"the conversation stopped taking files",
			() => ({ attachmentTarget: CHAT_ATTACHMENTS_UNAVAILABLE }),
		],
		[
			"its runtime was replaced",
			() => {
				const session = chatComposerSessionFixture("claude");
				session.page!.binding.runtime.runtimeGeneration = "replacement";
				return { session };
			},
		],
		["the surface closed the conversation", () => ({ disabled: true })],
		[
			"the session came to keep a send it could not confirm",
			(session) => ({ session: { ...session, retryTurnAvailable: true } }),
		],
		[
			"the session stopped being ready",
			(session) => ({ session: { ...session, phase: "connecting" } }),
		],
		[
			"the draft was changed",
			() => {
				writeDraft("look at that", [PICTURE]);
				return undefined;
			},
		],
	];
	it.each(changedWhileSaving)(
		"sends nothing when %s while its files were being saved",
		async (_name, change) => {
			let finishSave!: (paths: string[]) => void;
			vi.mocked(saveChatAttachments).mockImplementationOnce(
				() =>
					new Promise<string[]>((resolve) => {
						finishSave = resolve;
					}),
			);
			const mounted = mount();
			writeDraft("look at this", [PICTURE]);
			const { over } = await startSubmit(mounted);
			await vi.waitFor(() => expect(saveChatAttachments).toHaveBeenCalled());

			const next = change(mounted.session);
			if (next) mounted.rerender(next);
			await act(async () => {
				finishSave(["/saved/image.png"]);
				await over;
			});

			expect(await over).toBeUndefined();
			expect(mounted.session.send).not.toHaveBeenCalled();
			expect(mounted.send.attachments).toEqual([PICTURE]);
			expect(mounted.send.submissionInFlight).toBe(false);
		},
	);
});

describe("useChatComposerSend after the provider exited", () => {
	it("sends all the same, for the backend to start the Chat", async () => {
		const mounted = mount({ session: exitedSession() });
		writeDraft("hello");
		expect(await submit(mounted)).toBe("sent");
		expect(mounted.session.send).toHaveBeenCalledOnce();
		expect(mounted.send.draft).toBe("");
		expect(mounted.send.exitedSendRefused).toBe(false);
	});

	const refused = new DureBackendRequestError(
		"agent_conversation_runtime_unavailable",
		"agent_conversation_runtime_unavailable",
		{ kind: "operation", disposition: "terminal" },
	);

	it("puts a refused message before what was typed since, and says when no draft can take it", async () => {
		const session = exitedSession();
		let refuse!: () => unknown;
		session.send = vi.fn(
			(input, restore) =>
				new Promise<void>((_, reject) => {
					refuse = () => {
						const taken = restore?.(input, refused);
						reject(refused);
						return taken;
					};
				}),
		);
		const mounted = mount({ session });
		writeDraft("hello");
		const first = await startSubmit(mounted);
		await vi.waitFor(() => expect(session.send).toHaveBeenCalledOnce());
		await act(async () => {
			mounted.send.setDraft("and more");
		});
		await act(async () => {
			expect(refuse()).toBe(true);
			expect(await first.over).toBe("failed");
		});
		expect(mounted.send.draft).toBe("hello\nand more");

		const second = await startSubmit(mounted);
		await vi.waitFor(() => expect(session.send).toHaveBeenCalledTimes(2));
		cleanup();
		expect(refuse()).toBe(false);
		expect(await second.over).toBe("unconfirmed");
	});

	it("keeps the draft where the backend refuses, for that runtime alone, and asks again on the next send", async () => {
		const session = exitedSession();
		session.send = vi.fn(async (input, restore) => {
			restore?.(input, refused);
			throw refused;
		});
		const mounted = mount({ session });
		writeDraft("hello");
		expect(await submit(mounted)).toBe("failed");
		expect(mounted.send.draft).toBe("hello");
		mounted.rerender({
			session: {
				...session,
				inputRefusedFor: session.page!.binding.runtime,
			},
		});
		expect(mounted.send.exitedSendRefused).toBe(true);
		expect(mounted.send.attachmentError).toBeNull();
		expect(mounted.send.gate.send).toEqual({ kind: "ready" });

		expect(await submit(mounted)).toBe("failed");
		expect(session.send).toHaveBeenCalledTimes(2);

		// It ran again meanwhile and ended anew: nothing was refused since.
		const later = exitedSession();
		later.page!.binding.runtime.providerEpoch = "later";
		mounted.rerender({
			session: { ...later, inputRefusedFor: session.page!.binding.runtime },
		});
		expect(mounted.send.exitedSendRefused).toBe(false);
	});

	it("returns a send left unconfirmed to the draft, once for that exit", async () => {
		const session = exitedSession();
		session.retryTurnAvailable = true;
		session.editRetryableTurn = vi.fn(async (restore) =>
			restore("original input"),
		);
		const mounted = mount({ session });
		await act(async () => {});

		expect(session.editRetryableTurn).toHaveBeenCalledOnce();
		expect(mounted.send.draft).toBe("original input");
		expect(mounted.send.exitedSendReturning).toBe(false);

		// The view still keeps the turn, as a return that failed would: the
		// person can return it again, and the hook does not by itself.
		mounted.rerender({ session: { ...session } });
		await act(async () => {});
		expect(session.editRetryableTurn).toHaveBeenCalledOnce();
		await act(async () => {
			mounted.send.restoreRetryableTurn();
		});
		expect(session.editRetryableTurn).toHaveBeenCalledTimes(2);
		expect(mounted.send.draft).toBe("original input\noriginal input");
	});
});

/** The hook over a real session controller, as each composer of a window
 * runs it over the window's one session. */
function ControlledSend({
	controller,
	base,
	into,
}: {
	controller: AgentChatSessionController;
	base: AgentChatSessionView;
	into: { send?: Send };
}) {
	const snapshot = useSyncExternalStore(
		controller.subscribe,
		controller.getSnapshot,
	);
	into.send = useChatComposerSend({
		disabled: false,
		session: {
			...base,
			...snapshot,
			send: (input, restore) => controller.send(input, restore),
			editRetryableTurn: (restore, exit) =>
				controller.editRetryableTurn(restore, exit),
		},
	});
	return null;
}

/** One session controller for the fixture's conversation, and composers over
 * it. `startTurn` is the provider's answer to a turn; `exits` lands the
 * provider's exit on the timeline the session follows. */
async function sharedSession(
	startTurn: () => Promise<"accepted">,
	{ failedRemovals = 0 }: { failedRemovals?: number } = {},
) {
	const routeAuthority = testDureBackendRouteAuthority("backend", "one");
	const base = chatComposerSessionFixture("claude");
	const page: AgentTimelinePageV1 = {
		...base.page!,
		liveText: [],
		rows: [sessionLifecycleRow(1, "session_ready", null)],
		finalCursor: { epoch: "timeline-1", sequence: 1 },
	};
	let invalidate: (event: AgentConversationInvalidationV1) => void = () => {};
	const client = conversationClientFixture(() => page, {
		read: async (request) => ({
			backend: routeAuthority.backend,
			routeAuthority,
			read: {
				type: "page",
				page: {
					...page,
					rows: page.rows.filter(
						(row) => row.cursor.sequence > (request.cursor?.sequence ?? 0),
					),
				},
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
		startTurn: vi.fn(startTurn),
	});
	const { store, stored } = memorySubmissionStore();
	// The record of a kept send is not always retired at the first try.
	let failing = failedRemovals;
	const remove = store.remove;
	store.remove = async (input) => {
		if (failing > 0) {
			failing -= 1;
			throw new Error("The record could not be removed");
		}
		await remove(input);
	};
	const controller = new AgentChatSessionController({
		agentId: "agent-1",
		interactionSessionId: "interaction-1",
		client,
		submissionStore: store,
	});
	controller.start();
	await vi.waitFor(() => expect(controller.getSnapshot().phase).toBe("ready"));
	return {
		controller,
		client,
		stored,
		/** One more composer over the session, as a surface that opens. */
		composer() {
			const into: { send?: Send } = {};
			render(<ControlledSend controller={controller} base={base} into={into} />);
			return {
				get send() {
					return into.send as Send;
				},
			};
		},
		async exits() {
			page.rows = [
				...page.rows,
				sessionLifecycleRow(2, "session_exited", '{"code":143,"signal":null}'),
			];
			page.finalCursor = { epoch: "timeline-1", sequence: 2 };
			await act(async () => {
				invalidate({
					kind: "changed",
					interactionSessionId: "interaction-1",
					timelineCursor: page.finalCursor,
					kinds: ["timeline"],
				});
			});
		},
	};
}

/** The provider process is gone: the host refuses the turn, and the session
 * keeps the send as one it could not confirm. */
const refusedByExitedProvider = async (): Promise<"accepted"> => {
	throw new DureBackendRequestError(
		"agent_conversation_provider_failed",
		"remote_query_exited",
		{ kind: "operation", disposition: "terminal" },
	);
};

// The pane's composer, Work's and the quick message box's sender (#3098) can
// each run the hook over the window's one session and the one draft.
describe("useChatComposerSend with two composers on one session", () => {
	it("sends one draft once when both are asked at the same time", async () => {
		const shared = await sharedSession(async () => "accepted");
		try {
			const first = shared.composer();
			const second = shared.composer();
			writeDraft("hello");

			let said: Sent[] = [];
			await act(async () => {
				said = await Promise.all([first.send.submit(), second.send.submit()]);
			});

			expect(said).toEqual(["sent", undefined]);
			expect(shared.client.startTurn).toHaveBeenCalledTimes(1);
			expect(first.send.draft).toBe("");
			expect(second.send.draft).toBe("");
		} finally {
			shared.controller.stop();
		}
	});

	it("sends one draft with its files once when both are asked at the same time", async () => {
		const shared = await sharedSession(async () => "accepted");
		try {
			const first = shared.composer();
			const second = shared.composer();
			writeDraft("look", [PICTURE]);

			let said: Sent[] = [];
			await act(async () => {
				said = await Promise.all([first.send.submit(), second.send.submit()]);
			});

			expect(said).toEqual(["sent", undefined]);
			expect(shared.client.startTurn).toHaveBeenCalledTimes(1);
			expect(first.send.draft).toBe("");
			expect(first.send.attachments).toEqual([]);
		} finally {
			shared.controller.stop();
		}
	});

	it("returns a send the exit left unconfirmed to the draft once, whichever composer asks", async () => {
		const shared = await sharedSession(refusedByExitedProvider);
		try {
			const first = shared.composer();
			const second = shared.composer();
			writeDraft("hello");
			expect(await submit(first)).toBe("unconfirmed");
			expect(shared.stored.size).toBe(1);

			await shared.exits();

			await vi.waitFor(() =>
				expect(shared.controller.getSnapshot().retryTurnAvailable).toBe(false),
			);
			expect(first.send.draft).toBe("hello");
			expect(second.send.draft).toBe("hello");
			expect(shared.stored.size).toBe(0);
		} finally {
			shared.controller.stop();
		}
	});

	it("does not return it again for a composer that opens after a return that failed", async () => {
		const shared = await sharedSession(refusedByExitedProvider, {
			failedRemovals: 1,
		});
		try {
			const first = shared.composer();
			writeDraft("hello");
			expect(await submit(first)).toBe("unconfirmed");
			await shared.exits();
			// The words reached the draft, and the session still keeps the send:
			// its record could not be retired.
			await vi.waitFor(() =>
				expect(shared.controller.getSnapshot().actionError).toBe(
					"The record could not be removed",
				),
			);
			expect(first.send.draft).toBe("hello");
			expect(shared.controller.getSnapshot().retryTurnAvailable).toBe(true);

			// Another surface opens on the conversation, as the quick message
			// box does each time it is shown.
			const second = shared.composer();
			await act(async () => {});

			expect(second.send.draft).toBe("hello");
			// The person can still return it themselves.
			expect(shared.controller.getSnapshot().retryTurnAvailable).toBe(true);
			expect(shared.stored.size).toBe(1);
		} finally {
			shared.controller.stop();
		}
	});
});

describe("useChatComposerSend with a queued message sent in Work", () => {
	const ID = "team-mention-0123456789abcdef0123456789abcdef";
	const [{ prompt }] = workMessages.messages;
	const { instructions, words } = openWorkMessage(prompt)!;
	const queued = () => {
		const session = chatComposerSessionFixture("claude");
		session.dequeueMessage = vi.fn(async (_id, restore) => {
			restore?.(prompt);
			return prompt;
		});
		return session;
	};

	it("opens the words alone and sends them inside the same instructions", async () => {
		const mounted = mount({ session: queued() });
		await act(async () => mounted.send.editQueuedMessage(ID));
		expect(mounted.send.draft).toBe(words);
		expect(mounted.send.editsWorkMessage).toBe(true);

		// In Work a slash starts no command.
		act(() => mounted.send.setDraft("/nope, use the other one"));
		expect(await submit(mounted)).toBe("sent");
		expect(mounted.session.send).toHaveBeenCalledExactlyOnceWith(
			`${instructions}> /nope, use the other one\n`,
			expect.any(Function),
			ID,
		);
		expect(mounted.send.editsWorkMessage).toBe(false);
	});

	it("still goes back to Work when its words are deleted and written anew", async () => {
		const mounted = mount({ session: queued() });
		await act(async () => mounted.send.editQueuedMessage(ID));
		act(() => mounted.send.setDraft(""));
		expect(mounted.send.editsWorkMessage).toBe(true);
		expect(await submit(mounted)).toBeUndefined();
		act(() => mounted.send.setDraft("New words"));
		expect(await submit(mounted)).toBe("sent");
		expect(mounted.session.send).toHaveBeenCalledExactlyOnceWith(
			`${instructions}> New words\n`,
			expect.any(Function),
			ID,
		);
	});

	it("is dropped when the person discards it", async () => {
		const mounted = mount({ session: queued() });
		await act(async () => mounted.send.editQueuedMessage(ID));
		act(() => mounted.send.discardWorkMessage());
		expect(mounted.send.draft).toBe("");
		expect(mounted.send.editsWorkMessage).toBe(false);
	});

	it("keeps a message that is only a file that is not on the computer", async () => {
		const only = `${instructions}>\n\nFiles sent with it, on this computer:\n\n- a.png: it could not be put on this computer\n`;
		const session = queued();
		session.dequeueMessage = vi.fn(async (_id, restore) => {
			restore?.(only);
			return only;
		});
		const mounted = mount({ session });
		await act(async () => mounted.send.editQueuedMessage(ID));
		expect(mounted.send.editsWorkMessage).toBe(true);
		expect(await submit(mounted)).toBe("sent");
		expect(session.send).toHaveBeenCalledExactlyOnceWith(only, expect.any(Function), ID);
	});

	it("comes back as the same edit when the session gives it back", async () => {
		const session = queued();
		session.send = vi.fn(async (input, restore) => {
			restore?.(input, new Error("refused"));
			throw new Error("refused");
		});
		const mounted = mount({ session });
		await act(async () => mounted.send.editQueuedMessage(ID));
		act(() => mounted.send.setDraft("Changed"));
		expect(await submit(mounted)).toBe("failed");
		expect(mounted.send.draft).toBe("Changed");
		expect(mounted.send.editsWorkMessage).toBe(true);
	});

	it("stays in the queue while the composer holds something else", async () => {
		const mounted = mount({ session: queued() });
		writeDraft("half a thought");
		await act(async () => mounted.send.editQueuedMessage(ID));
		expect(mounted.session.dequeueMessage).not.toHaveBeenCalled();
		expect(mounted.send.draft).toBe("half a thought");
		expect(mounted.send.commandNotice).toBe(t("agents.chat.takeBackNeedsEmptyInput"));
	});

	it("leaves an unconfirmed Work message retained while the composer holds something else", async () => {
		const session = queued();
		const answers: unknown[] = [];
		session.editRetryableTurn = vi.fn(async (restore) => {
			answers.push(restore(prompt, ID));
		});
		const mounted = mount({ session });
		writeDraft("half a thought");
		await act(async () => mounted.send.restoreRetryableTurn());
		expect(answers).toEqual([false]);
		expect(mounted.send.draft).toBe("half a thought");
	});
});
