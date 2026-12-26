import { describe, expect, it } from "vitest";
import type { AgentChatProviderResume } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { chatCardMessage } from "@/lib/agents/chat/chatCardMessage";
import { t } from "@/lib/i18n";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";

const lifecycle = (
	sequence: number,
	state: "session_ready" | "session_exited",
): AgentTimelineRowV1 => ({
	cursor: { epoch: "qa-timeline", sequence },
	item: {
		itemId: `lifecycle-${sequence}`,
		turnId: null,
		clientMessageId: null,
		providerMessageId: null,
		createdAtMs: sequence,
		body: { type: "lifecycle", state, detail: null },
	},
});
const session = (
	rows: AgentTimelineRowV1[],
	providerResume?: AgentChatProviderResume,
) =>
	qaChatSessionView({
		identity: {
			agentId: "agent-1",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
		rows,
		providerResume,
	});
const ready = session([lifecycle(1, "session_ready")]);
const exitedRows = [lifecycle(1, "session_ready"), lifecycle(2, "session_exited")];
const exited = session(exitedRows);
const resume = {
	run: "resumeProvider",
	label: t("agents.chat.resumeSession"),
} as const;

describe("chatCardMessage", () => {
	it("has no retry action while an answering backend is busy", () => {
		const retry = { ...ready, reconnecting: true, backendWait: "waiting" as const };
		expect(chatCardMessage(retry)).toBeUndefined();
		expect(chatCardMessage({ ...retry, backendWait: "busy" })).toEqual({
			text: t("work.conversation.busyHere"),
		});
	});

	it("has nothing to say about a conversation that is there or just connecting", () => {
		expect(chatCardMessage(ready)).toBeUndefined();
		for (const phase of ["detached", "connecting"] as const) {
			expect(chatCardMessage({ phase, reconnecting: false })).toBeUndefined();
		}
	});

	it("says the session is gone and offers Resume", () => {
		expect(chatCardMessage(exited)).toEqual({
			text: t("sessions.recovery.ended"),
			action: resume,
		});
	});

	it("says what became of a Resume that did not bring it back", () => {
		expect(
			chatCardMessage(
				session(exitedRows, { exitItemId: "lifecycle-2", state: "not_restarted" }),
			),
		).toEqual({ text: t("agents.chat.resumeNotRestarted"), action: resume });
	});

	it("reads a queued prompt that waits on a Resume or its own login as an ended session (#3475)", () => {
		const resumeWait = {
			...ready,
			runtimeWait: { kind: "resume", attentionId: "wait:resume:message-1" },
		};
		expect(chatCardMessage(resumeWait)).toEqual({
			text: t("sessions.recovery.ended"),
			action: resume,
		});
		const loginWait = {
			...ready,
			runtimeWait: {
				kind: "login",
				code: "codex_app_server_credential_unavailable",
				attentionId: "wait:codex_app_server_credential_unavailable:message-1",
			},
		};
		// As a Resume refused for that login reads.
		expect(chatCardMessage(loginWait)).toEqual({
			text: t("agents.chat.resumeFailed", {
				reason: t("agents.runtime.keptLogin.signedOut"),
			}),
			action: resume,
		});
		// A person's fix says so, as its alert does, with the Resume after it.
		expect(
			chatCardMessage({
				...ready,
				runtimeWait: { kind: "person", attentionId: "wait:person:message-1" },
			}),
		).toEqual({ text: t("agents.chat.waitsForFix"), action: resume });
		// A kind this app doesn't know says nothing more than its error does.
		expect(
			chatCardMessage({
				...ready,
				runtimeWait: {
					kind: "future_kind",
					attentionId: "wait:future:message-1",
				},
			}),
		).toBeUndefined();
	});

	it("says the session is being reopened for as long as a Resume runs", () => {
		const reopening = { text: t("terminal.recovery.resuming") };
		const resuming = session(exitedRows, {
			exitItemId: "lifecycle-2",
			state: "resuming",
		});
		expect(chatCardMessage(resuming)).toEqual(reopening);
		// It reads the conversation again on its way.
		for (const phase of ["ready", "connecting"] as const) {
			expect(
				chatCardMessage({ ...resuming, phase, reconnecting: true }),
			).toEqual(reopening);
		}
	});

	it("offers to load a conversation again that a Resume could not read back", () => {
		const relaunched = session(exitedRows, {
			exitItemId: "lifecycle-2",
			state: "relaunched",
			runtime: { runtimeGeneration: "runtime-2", providerEpoch: "query-2" },
		});
		expect(chatCardMessage(relaunched)).toEqual({
			text: t("terminal.recovery.resuming"),
		});
		expect(chatCardMessage({ ...relaunched, phase: "error" })).toEqual({
			text: t("agents.chat.loadFailed"),
			action: { run: "retryConnection", label: t("common.retry") },
		});
	});

	it("says that it reconnects while it does, also for an exited session", () => {
		const reconnecting = { text: t("agents.chat.reconnecting") };
		expect(chatCardMessage({ ...ready, reconnecting: true })).toEqual(reconnecting);
		expect(chatCardMessage({ ...exited, reconnecting: true })).toEqual(reconnecting);
	});

	it("offers to try a conversation that could not be loaded again, also between its own tries", () => {
		const action = { run: "retryConnection", label: t("common.retry") };
		expect(chatCardMessage({ phase: "error", reconnecting: false })).toEqual({
			text: t("agents.chat.loadFailed"),
			action,
		});
		expect(chatCardMessage({ phase: "error", reconnecting: true })).toEqual({
			text: t("agents.chat.reconnecting"),
			action,
		});
	});
});
