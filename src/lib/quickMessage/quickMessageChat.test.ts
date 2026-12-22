import { describe, expect, it } from "vitest";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";
import { t } from "@/lib/i18n";
import { type QuickChatComposer, quickChatSays } from "@/lib/quickMessage/quickMessageChat";

type Rules = Parameters<typeof chatComposerGate>[0];

/** A composer that is ready to send what is written. */
const READY: Rules = {
	disabled: false,
	draftMoving: false,
	replacing: false,
	switching: false,
	submitting: false,
	sessionReady: true,
	sessionSending: false,
	unconfirmedSend: false,
	providerExited: false,
	hasContent: true,
};

/** The composer as the sender reads it, with Send's gate by the composer's
 * own rules. */
const composer = (rules: Partial<Rules> = {}, more: Partial<QuickChatComposer> = {}): QuickChatComposer => ({
	send: chatComposerGate({ ...READY, ...rules }).send,
	phase: rules.sessionReady === false ? "connecting" : "ready",
	reconnecting: false,
	read: true,
	said: true,
	updatingData: false,
	exitedSendReturning: false,
	...more,
});

describe("what a Chat agent's composer says to the quick message box", () => {
	it("leaves Send on while the composer is ready, and for an empty draft, which the box sees itself", () => {
		expect(quickChatSays(composer())).toEqual({ sending: false });
		expect(quickChatSays(composer({ hasContent: false }))).toEqual({ sending: false });
	});

	it("leaves Send on while the agent waits for an approval or an answer, with what it waits for and the way to Dure", () => {
		const waiting = composer({}, { waitsFor: t("agents.chat.permissionRequired") });
		expect(quickChatSays(waiting)).toEqual({ sending: false, inDure: t("agents.chat.permissionRequired") });
		// Also before anything is written: the line is of the agent, not of the draft.
		expect(quickChatSays({ ...waiting, send: chatComposerGate({ ...READY, hasContent: false }).send })).toEqual({
			sending: false,
			inDure: t("agents.chat.permissionRequired"),
		});
	});

	it("turns Send off for a cloud conversation that lost its thread, in Work's words", () => {
		expect(quickChatSays(composer({ disabled: true }, { lostThreadIn: "Codex" }))).toEqual({
			held: t("work.cloud.notResumable", { provider: "Codex" }),
			sending: false,
		});
	});

	it("turns Send off with no line while the draft is on its way between windows", () => {
		expect(quickChatSays(composer({ draftMoving: true }))).toEqual({ held: "", sending: false });
	});

	it("turns Send off while a pick waits for the backend's answer, in the composer's words", () => {
		expect(quickChatSays(composer({ switching: true }))).toEqual({ held: t("agents.chat.switching"), sending: false });
	});

	it("says a send is on its way: its own, with the Host its files upload to, and another surface's", () => {
		expect(quickChatSays(composer({ submitting: true }))).toEqual({
			held: t("agents.nativeChat.reason.sending"),
			sending: true,
		});
		expect(quickChatSays(composer({ submitting: true }, { uploadingHost: "build" }))).toEqual({
			held: t("agents.chat.attachmentUploading", { host: "build" }),
			sending: true,
		});
		expect(quickChatSays(composer({ sessionSending: true }))).toEqual({
			held: t("agents.nativeChat.reason.sending"),
			sending: true,
		});
	});

	it("says nothing yet while the session first connects: a Send asked for then waits for its word", () => {
		for (const phase of ["detached", "connecting"] as const) {
			expect(quickChatSays(composer({ sessionReady: false }, { phase, read: false, said: false }))).toEqual({
				held: "",
				sending: false,
				unread: true,
			});
		}
	});

	it("turns Send off while the session connects again, in the conversation's words", () => {
		const off = (more: Partial<QuickChatComposer>) => quickChatSays(composer({ sessionReady: false }, more));
		// With nothing read, as after a retry of a load that failed.
		expect(off({ read: false })).toEqual({ held: t("agents.chat.connecting"), sending: false });
		// With the conversation read before the connection dropped.
		expect(off({ reconnecting: true })).toEqual({ held: t("agents.chat.reconnecting"), sending: false });
		// A load that failed, with a retry on its way.
		expect(off({ phase: "error", read: false, reconnecting: true, error: "backend_unreachable" })).toEqual({
			held: t("agents.chat.reconnecting"),
			sending: false,
		});
		// This computer's backend updates its data first.
		for (const phase of ["detached", "connecting", "error"] as const) {
			expect(off({ phase, read: false, said: false, updatingData: true })).toEqual({
				held: t("common.backend.updatingData"),
				sending: false,
			});
		}
	});

	it("turns Send off for a conversation that did not load, with why and the way to Dure", () => {
		const failed = (more: Partial<QuickChatComposer>) =>
			quickChatSays(composer({ sessionReady: false }, { phase: "error", read: false, said: false, ...more }));
		expect(failed({ error: "The backend did not answer." })).toEqual({
			held: "",
			sending: false,
			inDure: "The backend did not answer.",
		});
		expect(failed({})).toEqual({ held: "", sending: false, inDure: t("agents.chat.loadFailed") });
		// The conversation was read before: the same, with what was read kept.
		expect(failed({ read: true }).inDure).toBe(t("agents.chat.loadFailed"));
	});

	it("turns Send off for a send the session keeps unconfirmed, with what it says of it and the way to Dure", () => {
		expect(
			quickChatSays(composer({ unconfirmedSend: true }, { actionError: t("ipc.agentConversation.deliveryUnconfirmed") })),
		).toEqual({ held: "", sending: false, inDure: t("ipc.agentConversation.deliveryUnconfirmed") });
		expect(quickChatSays(composer({ unconfirmedSend: true }))).toEqual({
			held: "",
			sending: false,
			inDure: t("ipc.agentConversation.deliveryUnconfirmed"),
		});
		// A backend's token is said as the composer says it.
		expect(
			quickChatSays(composer({ unconfirmedSend: true }, { actionError: "agent_conversation_provider_failed" })).inDure,
		).toBe(t("agents.chat.error.providerFailed"));
	});

	it("turns Send off once the provider exited, in the composer's words, with the way to Dure", () => {
		const exited = { held: "", sending: false, inDure: t("agents.chat.providerExited") };
		expect(quickChatSays(composer({ providerExited: true }))).toEqual(exited);
		// A send the exit left unconfirmed is due back in the draft, then on
		// its way there: neither is said as a send, nor as one to retry.
		expect(
			quickChatSays(composer({ providerExited: true, unconfirmedSend: true }, { exitedSendReturning: true })),
		).toEqual(exited);
		expect(
			quickChatSays(
				composer({ providerExited: true, unconfirmedSend: true, sessionSending: true }, { exitedSendReturning: true }),
			),
		).toEqual(exited);
		// What waits or is typed says nothing over it.
		expect(
			quickChatSays(composer({ providerExited: true }, { waitsFor: "Read file", command: { named: "/clear", words: "/clear" } })),
		).toEqual(exited);
	});

	it("turns Send off for one of Dure's own commands, names it, and shows the way to the agent's pane in Dure, which alone runs it", () => {
		for (const command of ["/clear", "/model"]) {
			// Held for those words alone, as written: other words are a message.
			expect(quickChatSays(composer({}, { command: { named: command, words: ` ${command} ` } }))).toEqual({
				held: "",
				heldForWords: ` ${command} `,
				sending: false,
				inDure: t("app.quickMessage.commandInDure", { command }),
				inDurePane: true,
			});
		}
		// Every other way to Dure leads to the agent's row in Work.
		expect(quickChatSays(composer({}, { waitsFor: "Read file" }))).not.toHaveProperty("inDurePane");
		expect(quickChatSays(composer({ providerExited: true }))).not.toHaveProperty("inDurePane");
		// Over what the agent waits for: it is what the person is doing now.
		const clear = { named: "/clear", words: "/clear" };
		expect(quickChatSays(composer({}, { command: clear, waitsFor: "Read file" })).inDure).toBe(
			t("app.quickMessage.commandInDure", { command: "/clear" }),
		);
		// Not over a rule that closes Send for now, which is of no words.
		expect(quickChatSays(composer({ sessionSending: true }, { command: clear }))).toEqual({
			held: t("agents.nativeChat.reason.sending"),
			sending: true,
		});
		for (const rule of [{ providerExited: true }, { sessionReady: false }, { switching: true }, { draftMoving: true }]) {
			expect(quickChatSays(composer(rule, { command: clear }))).not.toHaveProperty("heldForWords");
		}
	});

	it("leaves Send on for a message of Work's that is being edited, and says so in the composer's heading, with the way to Dure", () => {
		const editing = { sending: false, inDure: t("agents.chat.editingWorkMessage") };
		expect(quickChatSays(composer({}, { editsWorkMessage: true }))).toEqual(editing);
		// Also with its words deleted: it is still that message.
		expect(quickChatSays(composer({ hasContent: false }, { editsWorkMessage: true }))).toEqual(editing);
		// What the agent waits on comes first, and a rule that closes Send.
		expect(quickChatSays(composer({}, { editsWorkMessage: true, waitsFor: "Read file" })).inDure).toBe("Read file");
		expect(quickChatSays(composer({ providerExited: true }, { editsWorkMessage: true })).inDure).toBe(
			t("agents.chat.providerExited"),
		);
		expect(quickChatSays(composer({ switching: true }, { editsWorkMessage: true }))).not.toHaveProperty("inDure");
		// It leads to the agent's row in Work, where the composer shows it.
		expect(quickChatSays(composer({}, { editsWorkMessage: true }))).not.toHaveProperty("inDurePane");
	});
});
