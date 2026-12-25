// A Chat that ended, with a message written in its composer (#3963), for
// `pnpm ui:capture`. `?scene=` picks what shows: `ended` (the default) before
// Send; `starting` once the backend took the message and starts the Chat;
// `refused` once the backend refused it, as for a Chat its person stopped;
// `waits` a queued message that waits on a Resume. `-narrow` draws it in a
// narrow pane. The session is a fixture: nothing runs behind it.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { setLang, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";
import { useStore } from "@/store";
import "@/index.css";

const [scene, narrow] = (
	new URLSearchParams(location.search).get("scene") ?? "ended"
).split("-");
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);

const identity = {
	agentId: "qa-chat-ended",
	backendProfileId: "local",
	interactionSessionId: "qa-chat-ended-conversation",
};
const DRAFT = "Also update the README example.";
const REFUSED = "agent_conversation_runtime_unavailable";

const row = (
	sequence: number,
	body: AgentTimelineRowV1["item"]["body"],
): AgentTimelineRowV1 => ({
	cursor: { epoch: "qa-timeline", sequence },
	item: {
		itemId: `qa-${sequence}`,
		turnId: null,
		clientMessageId: null,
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
const base = qaChatSessionView({
	identity,
	rows: scene === "waits" ? talk : [...talk, exit],
});

function EndedChat() {
	const [queued, setQueued] = useState(
		scene === "waits" ? ["Run the tests again."] : [],
	);
	const [refused, setRefused] = useState(false);
	const typography = useChatContentTypography();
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
				session={{
					...base,
					...(refused && { inputRefusedFor: base.page?.binding.runtime }),
					queuedMessages: queued.map((preview, at) => ({
						clientMessageId: `queued-${at}`,
						sequence: at + 1,
						preview,
					})),
					...(scene === "starting" && { startingInputId: "queued-0" }),
					...(scene === "waits" && {
						runtimeWait: { kind: "resume", attentionId: "wait:resume:queued-0" },
					}),
					send: async (input, restore) => {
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

useStore
	.getState()
	.updateChatDraft(identity, () => ({ text: DRAFT, attachments: [] }));
createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<EndedChat />
	</TooltipProvider>,
);

if (scene === "starting" || scene === "refused") {
	const timer = setInterval(() => {
		const send = document.querySelector<HTMLButtonElement>(
			`button[aria-label="${t("agents.chat.send")}"]`,
		);
		if (!send) return;
		clearInterval(timer);
		send.click();
	}, 100);
}
