// A Chat that ended, with a message written in its composer (#3963), for
// `pnpm ui:capture`. `?scene=` picks what shows: `ended` (the default) before
// Send; `starting` once the backend took the message and starts the Chat;
// `refused` once the backend refused it, as for a Chat its person stopped;
// `waits` a queued message that waits on a Resume; `unread` a message whose
// provider ended before reading it, waiting again (#3633), `given` the same
// Chat once it ran that message, `told` a Chat whose provider Dure only
// lost, once it ran Dure's notice of the cut, which holds the message,
// `both` a Chat that ran two messages its provider ended on in one turn,
// `toldBoth` a Chat that ran Dure's notice of the cut of such a turn,
// `withdrawn` a Chat whose notice of such a cut Dure withdrew, as it could
// not go on without a message its sender deleted (#5068), and
// `stopped` a Chat whose person pressed Stop in the turn its provider ended on.
// `deleted` is a message its sender deleted while a turn held it (#5097), and
// `deletedNotice` one of a cut turn whose notice went on without it.
// `unconfirmed` a message that joined a running turn and whose delivery Dure
// could not confirm (#4301), `unconfirmedNext` the same once its person sent
// a newer message, and `unconfirmedAlone` a page that does not hold it.
// A cloud error code shows that failed turn. `cloud_refused_followup` also
// gives the message back to the composer. `cloud_result_` and a state show where
// the changes of a cloud agent's turn are, and `cloud_push_` what Dure asked
// it to do with them; `cloud_question_` asks whether to bring them here. `cloud_allowed`
// draws the repositories in Settings that a lasting yes was given for.
// `cloud_private` gives a message with an email address back to the composer,
// `cloud_private_all` one with every kind of private detail, and
// `cloud_left_out` is a message Dure delivered without two of its details.
// `cloud_lost` is a cloud turn that lost its connection, whose answer Dure
// asks for, `cloud_answered` the same Chat once it came and
// `cloud_unanswered` once Dure took its question back.
// `failed_words`, `failed_limit` and `failed_again` are a turn that failed:
// with the provider's words alone, at a limit, and for a cause that may pass.
// `failed_limit_moves` is a Codex Chat at its limit that may go on with Claude
// Code, `failed_limit_moving` the same after the press, and
// `failed_limit_other_login` once the first login's folder couldn't take it.
// `failed_limit_both` is a Claude Code Chat whose other provider is at its
// limit too, and resets first.
// `moved_to_claude` is the same Chat once its person moved it, with the offer to
// do so by itself from then on.
// `failed_unconfirmed` is a start that nobody confirmed (#4817), and
// `failed_refused` one its host refused. `failed_deleted` is a turn that
// failed for a cause that may pass after its sender deleted the message it
// held (#5119): nothing is left to send again.
// `goes_on` is a turn that a passing fault cut off and Dure repairs by itself
// (#4529): `goes_on_unreached` while the provider can't be reached,
// `goes_on_soon` before Dure set the wait, and `goes_on_went` once the agent
// was told to go on.
// After the button of a cloud's missing step, `-waiting`, `-other` and `-sent`
// show what Dure does about it. `-narrow` draws a narrow pane, and `-ko` reads it in Korean.
// The session is a fixture: nothing runs behind it.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatRepairs } from "@/components/agents/chat/useChatRepairs";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { CloudPushes } from "@/components/settings/CloudPushes";
import { CloudUses } from "@/components/settings/CloudUses";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { beginCloudStepWait, updateCloudStepWait } from "@/lib/agents/chat/cloudStepWait";
import { DELIVERY_UNCONFIRMED_WORDS } from "@/lib/agents/chat/unconfirmedDelivery";
import { ensureLangLoaded, langSettingFrom, resolveLang, setLang, t } from "@/lib/i18n";
import { DureBackendRequestError, dureBackendInvokeFailure } from "@/lib/ipc/dureBackend";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";
import { cloudTurnFailures } from "@/qa/cloudTurnFailures";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { privateDetailRefusal } from "@/test/privateDetailRefusal";
import type { Agent } from "@/types";
import "@/index.css";

const params = new URLSearchParams(location.search);
const [scene, ...variants] = (params.get("scene") ?? "ended").split("-");
const narrow = variants.includes("narrow");
const lang = resolveLang(
	langSettingFrom(params.get("lang") ?? (variants.includes("ko") ? "ko" : "en")),
);
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

if (scene.startsWith("cloud_question_") || scene === "cloud_allowed" || scene === "cloud_uses") {
	const bridge = (
		window as unknown as {
			__TAURI_INTERNALS__: { invoke(command: string, args?: unknown): Promise<unknown> };
		}
	).__TAURI_INTERNALS__;
	const original = bridge.invoke.bind(bridge);
	bridge.invoke = async (command, args) => {
		if (command === "cloud_push_grants")
			return ["sample/repo", "sample/another-repository-with-a-long-name"].map((repository) => ({
				repository,
				seenBy: repository === "sample/repo" ? "public" : "internal",
				atMs: 1_798_300_000_000,
			}));
		if (command === "cloud_use_grants")
			return ["sample/repo", "sample/another-repository-with-a-long-name"].map((repository) => ({
				repository,
				clouds: repository === "sample/repo" ? ["codex", "claude"] : ["codex"],
				atMs: 1_798_300_000_000,
			}));
		const answer = await original(command, args);
		if (command !== "app_caps") return answer;
		const capabilities = answer as { features: string[] };
		return { ...capabilities, features: [...capabilities.features, "cloud-push.allowed-v1", "cloud-use.allowed-v1"] };
	};
}
const identity = {
	agentId: "qa-chat-ended",
	backendProfileId: scene === "cloud_question_server" ? "qa-server" : "local",
	interactionSessionId: "qa-chat-ended-conversation",
};
const DRAFT = "Also update the README example.";
const REFUSED = "agent_conversation_runtime_unavailable";

const row = (
	sequence: number,
	body: AgentTimelineRowV1["item"]["body"],
	clientMessageId: string | null = null,
	turnId: string | null = null,
): AgentTimelineRowV1 => ({
	cursor: { epoch: "qa-timeline", sequence },
	item: {
		itemId: `qa-${sequence}`,
		turnId,
		clientMessageId,
		providerMessageId: null,
		createdAtMs: sequence,
		body,
	},
});
const talk = [
	row(1, { type: "lifecycle", state: "session_ready", detail: null }),
	row(2, {
		type: "message",
		role: "user",
		markdown: "Rename `loadConfig` to `readConfig` and update its callers.",
	}),
	row(3, {
		type: "message",
		role: "assistant",
		markdown:
			"Renamed `loadConfig` to `readConfig` in six files. The test suite passes.",
	}),
];
const exit = row(4, {
	type: "lifecycle",
	state: "session_exited",
	detail: '{"reason":"ended_while_backend_was_down"}',
});
// The provider was stopped before it read the message: its turn fails as the
// runtime is replaced, and the message waits again under its second ID.
const UNREAD = "Run the tests on Windows too.";
const unread = [
	row(4, { type: "lifecycle", state: "turn_started", detail: null }, "qa-message"),
	row(5, { type: "message", role: "user", markdown: UNREAD }, "qa-message"),
	row(6, {
		type: "lifecycle",
		state: "session_exited",
		detail: '{"code":null,"signal":"SIGKILL"}',
	}),
	row(
		7,
		{ type: "lifecycle", state: "turn_failed", detail: "runtime_replaced" },
		"qa-message",
	),
	row(8, { type: "queued_input", state: "queued" }, "qa-message-queued"),
];
const given = [
	...unread,
	row(9, { type: "lifecycle", state: "session_ready", detail: null }),
	row(10, { type: "queued_input", state: "dispatched" }, "qa-message-queued"),
	row(
		11,
		{ type: "lifecycle", state: "turn_started", detail: null },
		"qa-message-queued",
	),
	row(12, { type: "message", role: "user", markdown: UNREAD }, "qa-message-queued"),
	row(13, {
		type: "message",
		role: "assistant",
		markdown: "They pass on Windows too: 212 tests.",
	}),
	row(
		14,
		{ type: "lifecycle", state: "turn_completed", detail: null },
		"qa-message-queued",
	),
];
// Dure only lost the provider, in a turn that held nothing but the message:
// no exit row, and the copy that runs is Dure's notice of the cut, which
// holds the message. Those words are the agent's.
const told = [
	...unread.filter((_, at) => at !== 2),
	...given.slice(unread.length, unread.length + 3),
	row(
		12,
		{
			type: "message",
			role: "user",
			markdown: `Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on this message, so here it is again:\n\n${UNREAD}\n\nIf you had begun on it, check what already happened before you repeat a step that changes something.`,
		},
		"qa-message-queued",
	),
	...given.slice(-2),
];
// A second message joined the turn while its provider stood frozen: it read
// neither, both wait again, and the second joins the turn the first begins.
const ALSO = "And on Linux.";
const both = [
	row(4, { type: "lifecycle", state: "turn_started", detail: null }, "qa-message", "qa-turn"),
	row(5, { type: "message", role: "user", markdown: UNREAD }, "qa-message", "qa-turn"),
	row(6, { type: "message", role: "user", markdown: ALSO }, "qa-also", "qa-turn"),
	row(7, {
		type: "lifecycle",
		state: "session_exited",
		detail: '{"code":null,"signal":"SIGKILL"}',
	}),
	row(
		8,
		{ type: "lifecycle", state: "turn_failed", detail: "runtime_replaced" },
		"qa-message",
		"qa-turn",
	),
	row(9, { type: "queued_input", state: "queued" }, "qa-message-queued"),
	row(10, { type: "queued_input", state: "queued" }, "qa-also-queued"),
	row(11, { type: "lifecycle", state: "session_ready", detail: null }),
	row(12, { type: "queued_input", state: "dispatched" }, "qa-message-queued"),
	row(
		13,
		{ type: "lifecycle", state: "turn_started", detail: null },
		"qa-message-queued",
	),
	row(14, { type: "message", role: "user", markdown: UNREAD }, "qa-message-queued"),
	row(15, { type: "queued_input", state: "dispatched" }, "qa-also-queued"),
	row(16, { type: "message", role: "user", markdown: ALSO }, "qa-also-queued"),
	row(17, {
		type: "message",
		role: "assistant",
		markdown: "They pass on Windows and on Linux: 212 tests each.",
	}),
	row(
		18,
		{ type: "lifecycle", state: "turn_completed", detail: null },
		"qa-message-queued",
	),
];
// Dure only lost the provider of that turn of two messages: no exit row, and
// the copy that runs is Dure's notice of the cut, which holds both in the
// order sent. Those words are the agent's.
const toldBoth = [
	...both.slice(0, 3),
	both[4],
	both[5],
	...both.slice(7, 10),
	row(
		14,
		{
			type: "message",
			role: "user",
			markdown: `Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on the messages of that turn, so here they are again:\n\n${UNREAD}\n\nThe message sent after it:\n\n${ALSO}\n\nIf you had begun on them, check what already happened before you repeat a step that changes something.`,
		},
		"qa-message-queued",
	),
	...both.slice(-2),
];
// The sender of the second of three messages deleted it while Dure's notice
// of the cut waited, and the store could not put the notice together again
// (#5068): the notice left the queue unsent, and under each message that is
// left the store says that its delivery could not be confirmed.
const saysUnconfirmed = (sequence: number, message: string) =>
	row(
		sequence,
		{
			type: "error",
			code: "agent_conversation_turn_unconfirmed",
			message: DELIVERY_UNCONFIRMED_WORDS,
		},
		message,
		"qa-turn",
	);
// What the backend gives of a message its sender deleted (#5097): the
// message's own row as that fact, `inPlace`, and the row that tells of the
// delete, where it happened.
const saysDeleted = (sequence: number, message: string, inPlace = false) =>
	row(
		sequence,
		{
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "deleted",
			value: inPlace ? { clientMessageId: message, message: true } : { clientMessageId: message },
		},
		message,
		inPlace ? "qa-turn" : null,
	);
const LATER = "And send me the numbers.";
const three = [
	...both.slice(0, 2),
	saysDeleted(6, "qa-also", true),
	row(7, { type: "message", role: "user", markdown: LATER }, "qa-later", "qa-turn"),
];
const withdrawn = [
	...three,
	both[4],
	row(9, { type: "lifecycle", state: "session_ready", detail: null }),
	row(10, { type: "queued_input", state: "queued" }, "qa-message-queued"),
	row(11, { type: "queued_input", state: "canceled" }, "qa-message-queued"),
	saysUnconfirmed(12, "qa-message"),
	saysUnconfirmed(13, "qa-later"),
	saysDeleted(14, "qa-also"),
];
// The sender of the second message deleted it while the turn that held it
// ran: the agent answers what is left.
const deleted = [
	...three,
	row(8, {
		type: "message",
		role: "assistant",
		markdown: "They pass on Windows: 212 tests. The numbers are in `test-report.md`.",
	}, null, "qa-turn"),
	row(9, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-message", "qa-turn"),
	saysDeleted(10, "qa-also"),
];
// The same delete while Dure's notice of the cut waited: the notice went on
// without that message (#5005), and the turn that ran it holds the other two.
const deletedNotice = [
	...three,
	both[4],
	row(9, { type: "lifecycle", state: "session_ready", detail: null }),
	row(10, { type: "queued_input", state: "queued" }, "qa-message-queued"),
	saysDeleted(11, "qa-also"),
	row(12, { type: "queued_input", state: "dispatched" }, "qa-message-queued"),
	row(13, { type: "lifecycle", state: "turn_started", detail: null }, "qa-message-queued"),
	row(
		14,
		{
			type: "message",
			role: "user",
			markdown: `Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on the messages of that turn, so here they are again:\n\n${UNREAD}\n\nThe message sent after it:\n\n${LATER}\n\nIf you had begun on them, check what already happened before you repeat a step that changes something.`,
		},
		"qa-message-queued",
	),
	row(15, {
		type: "message",
		role: "assistant",
		markdown: "They pass on Windows: 212 tests. The numbers are in `test-report.md`.",
	}),
	row(16, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-message-queued"),
];
// The person pressed Stop in the turn, and the provider, frozen, never acted
// on it. Dure kept the Stop, which draws nothing: the turn ends as stopped
// when its runtime is replaced, and the message is not given again.
const stopped = [
	...both.slice(0, 2),
	row(
		6,
		{ type: "provider_evidence", namespace: "dure", kind: "turn_stop_asked", value: {} },
		"qa-message",
		"qa-turn",
	),
	both[3],
	row(8, { type: "lifecycle", state: "turn_canceled", detail: null }, "qa-message", "qa-turn"),
	row(9, { type: "lifecycle", state: "session_ready", detail: null }),
];
// A message waited, Dure handed it to the running turn and got no answer:
// the store says so under the message's ID, in that turn.
const unconfirmed = [
	row(4, { type: "lifecycle", state: "turn_started", detail: null }, "qa-message", "qa-turn"),
	row(5, { type: "message", role: "user", markdown: UNREAD }, "qa-message", "qa-turn"),
	row(6, { type: "message", role: "assistant", markdown: "Starting the Windows run." }, null, "qa-turn"),
	row(7, { type: "queued_input", state: "queued" }, "qa-joined"),
	row(8, { type: "queued_input", state: "dispatched" }, "qa-joined"),
	row(9, { type: "message", role: "user", markdown: "Use the release build." }, "qa-joined", "qa-turn"),
	row(
		10,
		{
			type: "error",
			code: "agent_conversation_turn_unconfirmed",
			message:
				"Message delivery could not be confirmed. Check the conversation before sending again.",
		},
		"qa-joined",
		"qa-turn",
	),
	row(
		11,
		{ type: "message", role: "assistant", markdown: "The Windows run passed: 412 tests." },
		null,
		"qa-turn",
	),
	row(12, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-message", "qa-turn"),
];
const unconfirmedNext = [
	...unconfirmed,
	row(13, { type: "lifecycle", state: "turn_started", detail: null }, "qa-next", "qa-next-turn"),
	row(
		14,
		{ type: "message", role: "user", markdown: "Did you use the release build?" },
		"qa-next",
		"qa-next-turn",
	),
	row(
		15,
		{ type: "message", role: "assistant", markdown: "No, the debug build. Running it again." },
		null,
		"qa-next-turn",
	),
];
const SCENES: Record<string, AgentTimelineRowV1[]> = {
	unread,
	given,
	told,
	both,
	toldBoth,
	withdrawn,
	deleted,
	deletedNotice,
	stopped,
	unconfirmed,
	unconfirmedNext,
	unconfirmedAlone: unconfirmed.filter((_, at) => at < 3 || at > 5),
};
const followup = scene === "cloud_refused_followup";
const cloud = cloudTurnFailures.find(({ code }) => code === (followup ? "cloud_sign_in" : scene));
if (cloud) {
	SCENES[scene] = [
		...unread.slice(0, 2),
		row(6, { type: "error", code: cloud.code, message: cloud.words }, "qa-message"),
		row(7, { type: "lifecycle", state: "turn_failed", detail: cloud.reason }, "qa-message"),
	];
}
const PRIVATE: Record<string, { kinds: string[]; text: string } | undefined> = {
	cloud_private: { kinds: ["email"], text: "Ask nara@example.com which release date works." },
	cloud_private_all: {
		kinds: ["home_path", "email", "login", "private_host", "key"],
		text: "The notes are in /home/nara/release, and nara@example.com knows the login, the computer and the token.",
	},
};
const checked = PRIVATE[scene];
if (checked) SCENES[scene] = [];
const leftOut = scene === "cloud_left_out";
if (leftOut)
	SCENES[scene] = [
		row(4, { type: "lifecycle", state: "turn_started", detail: null }, "qa-message"),
		row(5, {
			type: "notice",
			notice: { kind: "child_results", parts: [{ agentId: "windows-tests", name: "windows-tests", outcome: "turn_completed" }], revision: "1" },
			markdown: "The Windows run failed for nara@example.com. The log is in /home/nara/release/windows.log.",
		}, "qa-message"),
		row(6, { type: "message", role: "assistant", markdown: "I am looking into the Windows run." }, "qa-message"),
		row(7, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-message"),
	];
const FAILURES = {
	failed_words: { reason: "provider_error", code: "codex_app_server_error", words: "stream disconnected before completion: the response ended early" },
	failed_limit: { reason: "usage_limit", code: "usage_limit", words: "You've hit your usage limit. Try again later." },
	failed_limit_moves: { reason: "usage_limit", code: "usage_limit", words: "You've hit your usage limit. Try again later." },
	failed_limit_both: { reason: "usage_limit", code: "usage_limit", words: "You've hit your usage limit. Try again later." },
	failed_limit_moving: { reason: "usage_limit", code: "usage_limit", words: "You've hit your usage limit. Try again later." },
	failed_limit_other_login: { reason: "usage_limit", code: "usage_limit", words: "You've hit your usage limit. Try again later." },
	failed_again: { reason: "provider_error", code: "provider_assistant_error", words: "API Error: 529 Overloaded." },
	failed_deleted: { reason: "provider_error", code: "provider_assistant_error", words: "API Error: 529 Overloaded." },
} as const;
/** The unread message's turn, which worked and then failed for a provider
 * error with these facts. */
function failedRows(error: string, status: number | null, words: string): AgentTimelineRowV1[] {
	return [
		...unread.slice(0, 2),
		row(6, { type: "message", role: "assistant", markdown: "Starting the Windows run." }, "qa-message"),
		row(7, { type: "provider_evidence", namespace: "provider.claude", kind: "turn_failure_cause", value: { error, status } }, "qa-message"),
		row(8, { type: "error", code: "provider_assistant_error", message: words }, "qa-message"),
		row(9, { type: "lifecycle", state: "turn_failed", detail: "provider_error" }, "qa-message"),
	];
}
const failure = Object.hasOwn(FAILURES, scene) ? FAILURES[scene as keyof typeof FAILURES] : undefined;
if (failure) {
	const ended = row(8, { type: "lifecycle", state: "turn_failed", detail: failure.reason }, "qa-message");
	ended.item.createdAtMs = Date.now() - 240_000;
	const [started, asked] = unread;
	SCENES[scene] = [
		{ ...started, item: { ...started.item, createdAtMs: Date.now() - 600_000 } },
		// The backend gives a deleted message's own row as that fact.
		scene === "failed_deleted"
			? row(5, { type: "provider_evidence", namespace: "dure.delivery", kind: "deleted", value: { clientMessageId: "qa-message", message: true } }, "qa-message")
			: asked,
		...(scene === "failed_again" || scene === "failed_deleted"
			? [row(6, { type: "provider_evidence", namespace: "provider.claude", kind: "turn_failure_cause", value: { error: "server_error", status: 529 } }, "qa-message")]
			: [row(6, { type: "message", role: "assistant", markdown: "Starting the Windows run." }, "qa-message")]),
		row(7, { type: "error", code: failure.code, message: failure.words }, "qa-message"),
		ended,
	];
}
const closedStart = scene === "failed_unconfirmed" || scene === "failed_refused";
if (closedStart) {
	const ended = row(7, { type: "lifecycle", state: "turn_failed", detail: "provider_error" }, "qa-message");
	ended.item.createdAtMs = Date.now() - 240_000;
	const saysSo = row(6, { type: "error", code: "agent_conversation_turn_unconfirmed", message: DELIVERY_UNCONFIRMED_WORDS }, "qa-message");
	const [started, asked] = unread;
	SCENES[scene] = [
		{ ...started, item: { ...started.item, createdAtMs: ended.item.createdAtMs - 60_000 } },
		asked,
		...(scene === "failed_unconfirmed" ? [saysSo] : []),
		ended,
	];
}
const goesOn = scene.startsWith("goes_on");
if (goesOn) {
	const cut = failedRows("server_error", null, "API Error: Connection dropped (ECONNRESET)");
	SCENES[scene] = [
		...cut,
		...(scene === "goes_on_went"
			? [
					row(10, { type: "lifecycle", state: "turn_started", detail: null }, "qa-went-on"),
					row(11, { type: "notice", notice: { kind: "cut_turn", revision: "cut-turn" }, markdown: "Your last answer was cut off. Check what a command you had started has done, then go on." }, "qa-went-on"),
					row(12, { type: "message", role: "assistant", markdown: "The Windows run had finished. 212 tests pass." }, "qa-went-on"),
					row(13, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-went-on"),
				]
			: []),
	];
	useStore.setState({ agents: [agentFixture({ id: identity.agentId, name: "release-notes", provider: "claude" })] });
	const waits = scene === "goes_on" || scene === "goes_on_unreached";
	useAgentAttention.setState({
		displayStates: { [identity.agentId]: "waiting" },
		recoveryWaits: waits ? { [identity.agentId]: Date.now() + 60_000 } : {},
		recoveryFaults: waits
			? { [identity.agentId]: { agentId: identity.agentId, attemptId: "attempt-1", cause: "connection_lost", ...(scene === "goes_on_unreached" && { unreached: true }) } }
			: {},
	});
}
// `_address` warns of one commit in a public repository, `_addresses` of more than it names where Dure can't tell who sees it.
const [, cloudResult, addresses] = scene.match(/^cloud_result_(.+?)(_address(?:es)?)?$/) ?? [];
if (cloudResult) {
	const branch = "codex/dure-3f9a1c07b2d84e6f5a10";
	const commit = "8d2f6b1e4c7a90352d1b6f8e0a4c9b7d3e5f1a26";
	SCENES[scene] = [
		...unread.slice(0, 2),
		row(
			6,
			{
				type: "message",
				role: "assistant",
				markdown: `The tests now run on Windows too: 212 pass.\n\nBranch \`${branch}\` at \`${commit}\``,
			},
			"qa-message",
		),
		row(
			7,
			{
				type: "provider_evidence",
				namespace: "dure",
				kind: "cloud_result",
				value: {
					branch,
					commit,
					state: cloudResult,
					...(addresses && {
						addressWarning:
							addresses === "_address"
								? { repository: "public", count: 1, commits: [commit] }
								: { repository: "unknown", count: 23, commits: Array.from({ length: 20 }, (_, at) => commit.slice(at) + commit.slice(0, at)) },
					}),
				},
			},
			"qa-message",
		),
		row(8, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-message"),
	];
}
const cloudPush = scene.match(/^cloud_push_(private|internal|public|unknown|allowed)$/)?.[1];
if (cloudPush) {
	SCENES[scene] = [
		...unread.slice(0, 2),
		row(
			6,
			{
				type: "provider_evidence",
				namespace: "dure",
				kind: "cloud_push_request",
				value: { branch: "codex/dure-3f9a1c07b2d84e6f5a10", repository: cloudPush === "allowed" ? "public" : cloudPush, allowed: cloudPush === "allowed" },
			},
			"qa-message",
		),
		row(7, { type: "message", role: "assistant", markdown: "The tests now run on Windows too: 212 pass." }, "qa-message"),
		row(8, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-message"),
	];
}
const ASKED =
	"Dure lost its connection to your last turn, so your answer did not arrive here. Repeat your final answer of that turn word for word, with the line that names your pushed commit if it had one. Do no new work. If that turn did not finish, say briefly what is done and what is left.";
const LOST_ANSWER = { kind: "lost_answer", revision: "lost-answer" } as const;
const lost = scene === "cloud_lost" || scene === "cloud_answered" || scene === "cloud_unanswered";
if (lost) {
	const cause = "Dure restarted while the turn was running.";
	SCENES.cloud_lost = [
		...unread.slice(0, 2),
		row(
			6,
			{
				type: "lifecycle",
				state: "session_exited",
				detail: JSON.stringify({
					kind: "codex_cloud_contact_lost",
					reason: cause,
					cause,
					cause_code: "restarted",
					resumable: true,
					followed: true,
				}),
			},
			"qa-message",
		),
		row(7, { type: "lifecycle", state: "session_ready", detail: null }, "qa-message"),
		row(8, { type: "queued_input", state: "queued" }, "cloud-answer-qa-6"),
	];
	SCENES.cloud_unanswered = [
		...SCENES.cloud_lost,
		row(9, { type: "queued_input", state: "canceled" }, "cloud-answer-qa-6"),
	];
	SCENES.cloud_answered = [
		...SCENES.cloud_lost,
		row(9, { type: "queued_input", state: "dispatched" }, "cloud-answer-qa-6"),
		row(10, { type: "lifecycle", state: "turn_started", detail: null }, "cloud-answer-qa-6"),
		row(11, { type: "notice", notice: LOST_ANSWER, markdown: ASKED }, "cloud-answer-qa-6"),
		row(
			12,
			{ type: "message", role: "assistant", markdown: "They pass on Windows too: 212 tests." },
			"cloud-answer-qa-6",
		),
		row(13, { type: "lifecycle", state: "turn_completed", detail: null }, "cloud-answer-qa-6"),
	];
}
const cloudQuestion = scene.match(/^cloud_question_(private|internal|public|unknown|older|server|long)$/)?.[1];
if (cloudQuestion) {
	const repository = ["older", "server", "long"].includes(cloudQuestion) ? "public" : cloudQuestion;
	SCENES[scene] = [
		...unread.slice(0, 2),
		row(6, { type: "message", role: "assistant", markdown: "The tests now run on Windows too: 212 pass.\n\nChanges not pushed." }, "qa-message"),
		row(
			7,
			{
				type: "provider_evidence",
				namespace: "dure",
				kind: "cloud_changes_waiting",
				value: { branch: "codex/dure-3f9a1c07b2d84e6f5a10", repository, name: cloudQuestion === "long" ? "sample-company/another-repository-with-a-long-name" : "sample/repo" },
			},
			"qa-message",
		),
		row(8, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-message"),
		...(cloudQuestion === "older"
			? [
					row(9, { type: "message", role: "user", markdown: "How long do they take now?" }),
					row(10, { type: "message", role: "assistant", markdown: "Four minutes on Windows." }),
				]
			: []),
	];
}
const movedOn = scene === "moved_to_claude";
if (movedOn) {
	SCENES[scene] = [
		...unread.slice(0, 2),
		row(6, { type: "lifecycle", state: "turn_failed", detail: "usage_limit" }, "qa-message"),
		row(7, { type: "lifecycle", state: "turn_started", detail: null }, "qa-moved"),
		row(8, {
			type: "notice",
			notice: { kind: "account_move", stoppedBy: "usage_limit", provider: "claude", fromProvider: "codex", revision: "account-move" },
			markdown: "What was said before.",
		}, "qa-moved"),
		row(9, { type: "message", role: "assistant", markdown: "They pass on Windows too: 212 tests." }, "qa-moved"),
		row(10, { type: "lifecycle", state: "turn_completed", detail: null }, "qa-moved"),
	];
	const authority = testDureBackendRouteAuthority("backend", "generation");
	const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: unknown): Promise<unknown> } }).__TAURI_INTERNALS__;
	const original = bridge.invoke.bind(bridge);
	bridge.invoke = async (command, args) => {
		if (command === "dure_backend_profiles")
			return { schemaVersion: 1, profiles: [{ id: "local", default: true, kind: "local", target: { source: "local", hostId: "local" }, missingCapabilities: [], protocolSupported: true }] };
		if (command === "dure_backend_route_assert") return authority;
		const request = args as { operation?: string; body?: { providerId?: string } } | undefined;
		if (command !== "dure_backend_request" || request?.operation !== "provider_recovery.get") return original(command, args);
		const providerId = request.body?.providerId ?? "";
		return {
			schemaVersion: 1, routeAuthority: authority, backendId: authority.backend.id, backendGeneration: authority.backend.generation,
			result: {
				schemaVersion: 1, policy: null, goOnWith: [], terminalsGoOnWith: [],
				profiles: [{ schemaVersion: 1, providerId, referenceId: `${providerId}-work`, credentialGeneration: `generation-${providerId}` }],
			},
		};
	};
}
const hasTranscript = Object.hasOwn(SCENES, scene);
const waits = scene === "waits" || scene === "unread";
const base = qaChatSessionView({
	identity,
	rows:
		scene === "waits"
			? talk
			: hasTranscript
				? [...talk, ...SCENES[scene]]
				: [...talk, exit],
	...(cloud &&
		!followup && {
			latestFailure: { itemId: SCENES[scene][3].item.itemId, createdAtMs: 7, reason: cloud.reason, userInput: UNREAD },
		}),
	...(goesOn && scene !== "goes_on_went" && {
		latestFailure: { itemId: "qa-9", createdAtMs: Date.now(), reason: "provider_error", userInput: UNREAD },	}),
	...(closedStart && {
		latestFailure: { itemId: "qa-7", createdAtMs: Date.now() - 240_000, reason: "provider_error", userInput: UNREAD },
	}),
	...(failure && {
		latestFailure: { itemId: "qa-8", createdAtMs: Date.now() - 240_000, reason: failure.reason, userInput: scene === "failed_deleted" ? null : UNREAD },
	}),
});
if ((scene === "goes_on" || scene === "goes_on_unreached") && base.page) {
	const now = Date.now();
	base.page.recovery = { attemptId: "attempt-1", failureItemId: "qa-9", target: null, resumeAtMs: now + 60_000, stopped: null, turnState: null, createdAtMs: now };
}
const movesOn = scene === "failed_limit_moves" || scene === "failed_limit_moving" || scene === "failed_limit_other_login";
if (movesOn && base.page) base.page.binding.providerId = "codex";
if (movedOn && base.page)
	base.page.binding.executionProfile = { kind: "credential_reference", reference_id: "claude-work", credential_generation: "generation-claude" };
if ((cloud || cloudResult || cloudPush || cloudQuestion || lost || checked || leftOut) && base.page) {
	base.page.binding.providerId = "codex";
	base.page.place = { kind: "cloud" };
	if (cloud && !followup) base.page.binding.providerConversationRef = null;
	if (leftOut) base.page.privateDetailsOmitted = { "qa-message": 2 };
}

// After the button of a cloud's missing step: Dure looks for it, found another
// environment, or sent the message again.
const step = (["waiting", "other", "sent"] as const).find((state) => variants.includes(state));
if (cloud && step && base.page) {
	const itemId = SCENES[scene][3].item.itemId;
	base.page.binding.executionProfile = {
		kind: "credential_reference",
		reference_id: "qa-work",
		credential_generation: "1",
	};
	useStore.setState({
		agents: [{ id: identity.agentId, name: "tests", provider: "codex", projectId: "qa-project" } as Agent],
	});
	beginCloudStepWait(itemId);
	updateCloudStepWait(itemId, { before: [] });
	if (step === "other") updateCloudStepWait(itemId, { other: { id: "asenvcfg_web", name: "Web app" } });
	if (step === "sent") {
		updateCloudStepWait(itemId, { sent: true });
		base.resentFailureItemId = itemId;
	}
}

function EndedChat() {
	const [queued, setQueued] = useState(
		scene === "waits" ? ["Run the tests again."] : scene === "unread" ? [UNREAD] : scene === "cloud_lost" ? [ASKED] : [],
	);
	const [refused, setRefused] = useState(false);
	const typography = useChatContentTypography();
	const repairs = useChatRepairs(identity.agentId, base.page);
	return (
		<div
			className="flex h-screen flex-col"
			style={{
				background: typography.background,
				width: narrow ? 340 : undefined,
			}}
		>
			<AgentChatSurface
				typography={typography}
				recovery={
					cloud?.code === "cloud_sign_in"
						? { signIn: { label: t("agents.chat.recovery.signIn"), run: () => {} } }
						: scene === "failed_limit_both"
							? {
									limit: { resetsAtMs: Date.now() + 14_400_000 },
									continuesAtMs: Date.now() + 7_200_000,
									continuesOn: { from: "claude", to: "codex" },
									goOnWith: { provider: "codex", moving: false, run: () => {} },
								}
						: scene === "failed_limit" || movesOn
							? {
									switchAccount: { targetName: "work", run: () => {} },
									limit: { resetsAtMs: Date.now() + 7_200_000 },
									...(movesOn && {
										goOnWith: {
											provider: "claude",
											...(scene === "failed_limit_other_login" && { account: "home" }),
											moving: scene === "failed_limit_moving",
											run: () => {},
										},
										...(scene === "failed_limit_other_login" && {
											moveFailure: {
												provider: "claude",
												failed: true,
												reason: t("agents.accountSwitch.unchanged", { reason: t("agents.accountSwitch.accountFolderNamed", { account: "work", entries: "plugins" }) }),
											},
										}),
									}),
								}
							: goesOn
								? repairs
								: undefined
				}
				session={{
					...base,
					...(refused && { inputRefusedFor: base.page?.binding.runtime }),
					queuedMessages: queued.map((preview, at) => ({
						clientMessageId: `queued-${at}`,
						sequence: at + 1,
						preview,
						...(preview === ASKED && { notice: LOST_ANSWER }),
					})),
					...(scene === "starting" && { startingForInput: true }),
					...(waits && {
						runtimeWait: { kind: "resume", attentionId: "wait:resume:queued-0" },
					}),
					send: async (input, restore) => {
						if (followup && cloud) {
							const refusal = new DureBackendRequestError(
								"agent_conversation_provider_failed",
								cloud.words,
								{ kind: "operation", disposition: "terminal" },
								{ state: "failed", providerCode: cloud.code, clientMessageId: "qa-message" },
							);
							restore?.(input, refusal);
							throw refusal;
						}
						if (checked) {
							const refusal = dureBackendInvokeFailure(privateDetailRefusal(checked.kinds), "transport", "common.failed");
							restore?.(input, refusal);
							throw refusal;
						}
						if (scene !== "refused") return setQueued([...queued, input]);
						const refusal = new DureBackendRequestError(REFUSED, REFUSED, {
							kind: "operation",
							disposition: "terminal",
						});
						setRefused(true);
						restore?.(input, refusal);
						throw refusal;
					},
				}}
			/>
		</div>
	);
}

if (!hasTranscript || followup || checked) {
	useStore
		.getState()
		.updateChatDraft(identity, () => ({ text: checked?.text ?? (followup ? UNREAD : DRAFT), attachments: [] }));
}
createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		{scene === "cloud_allowed" || scene === "cloud_uses" ? (
			<div className="p-4" style={{ width: narrow ? 340 : 560 }}>
				{scene === "cloud_uses" ? <CloudUses /> : <CloudPushes />}
			</div>
		) : (
			<EndedChat />
		)}
	</TooltipProvider>,
);

if (variants.includes("later")) {
	const timer = setInterval(() => {
		const later = [...document.querySelectorAll("button")].find(
			({ textContent }) => textContent === t("agents.chat.cloudQuestion.notNow"),
		);
		if (!later) return;
		clearInterval(timer);
		later.click();
	}, 100);
}
if (scene === "starting" || scene === "refused" || followup || checked) {
	const timer = setInterval(() => {
		const send = document.querySelector<HTMLButtonElement>(
			`button[aria-label="${t("agents.chat.send")}"]`,
		);
		if (!send) return;
		clearInterval(timer);
		send.click();
	}, 100);
}
