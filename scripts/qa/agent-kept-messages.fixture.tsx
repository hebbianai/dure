// The line above a terminal agent's message box about the messages kept behind
// a handover (#4782), for `pnpm ui:capture`. `?scene=` names the state:
// `writing` the handover while two wait, `waiting` three after it arrived,
// `uncertain` one that may not have arrived with two behind it, `other` the
// first of three for another conversation, `failed` after Send it again was
// refused, and `long` a message of many lines. A language at its end reads it
// in that one. The backend's answers are fixtures: nothing runs behind them.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { NativeAgentLoad } from "@/components/agents/chat/AgentLoadLine";
import {
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, langSettingFrom, resolveLang, setLang, t } from "@/lib/i18n";
import type { AgentLoadV1, KeptMessages } from "@/lib/ipc/dureAgentLoad";
import { agentFixture } from "@/test/agentFixtures";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";
import "@/index.css";

const [scene, sizeOrLanguage, narrowLanguage] = (
	new URLSearchParams(location.search).get("scene") ?? "waiting"
).split("-");
const narrow = sizeOrLanguage === "narrow";
const language = narrow ? narrowLanguage : sizeOrLanguage;
const lang = resolveLang(langSettingFrom(language ?? "en"));
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const TEXT = "Run the tests on Windows too, and tell me which ones fail before you change anything.";
const unconfirmed = (
	patch: Partial<NonNullable<KeptMessages["unconfirmed"]>> = {},
) => ({
	count: 1,
	episode: "qa-message",
	state: "uncertain" as const,
	text: TEXT,
	...patch,
});
const SCENES: Record<string, Pick<AgentLoadV1, "handover" | "messages" | "digest">> = {
	digest: { digest: { count: 3, dueAtMs: new Date().setHours(14, 40, 0, 0) } },
	writing: {
		handover: { state: "writing", episode: "qa-handover" },
		messages: { waiting: 2 },
	},
	waiting: { messages: { waiting: 3 } },
	uncertain: { messages: { waiting: 2, unconfirmed: unconfirmed() } },
	other: {
		messages: {
			unconfirmed: unconfirmed({ count: 3, state: "other_conversation" }),
		},
	},
	failed: { messages: { unconfirmed: unconfirmed() } },
	long: {
		messages: {
			unconfirmed: unconfirmed({
				text: Array.from({ length: 12 }, (_, at) => `${at + 1}. ${TEXT}`).join("\n"),
			}),
		},
	},
};
const load = {
	heldUpSeconds: 0,
	todayCompactionCount: 0,
	todayHeldUpSeconds: 0,
	untilMs: 0,
	...SCENES[scene],
};
const bridge = (
	window as unknown as {
		__TAURI_INTERNALS__: {
			invoke(command: string, args?: unknown): Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args) => {
	if (command !== "dure_backend_request") return original(command, args);
	const { operation } = args as { operation: string };
	if (operation !== "agent_runtime.load.v1") throw new Error("qa_refused");
	return {
		...agentRuntimeBackendEnvelope(),
		result: { schemaVersion: 1, load },
	};
};

const agent = agentFixture({ provider: "claude" });

function Pane() {
	useEffect(() => {
		if (scene !== "failed") return;
		const timer = window.setInterval(() => {
			const again = [...document.querySelectorAll("button")].find(
				(button) => button.textContent === t("agents.handover.resend"),
			);
			if (!again) return;
			window.clearInterval(timer);
			again.click();
		}, 50);
		return () => window.clearInterval(timer);
	}, []);
	return (
		<div style={narrow ? { width: 340 } : undefined} className="@container/chat flex h-screen flex-col justify-end bg-background pb-2 text-foreground">
			<ChatComposerShell
				onSubmit={() => {}}
				notices={
					<NativeAgentLoad
						agent={agent}
						profile="local"
						runtime={{
							activity: "waiting",
							lifecycle: "running",
							attention: "none",
							terminalEpoch: "qa-terminal",
							revision: "1",
							observedThroughOutputSeq: "1",
							source: "provider_event",
						}}
					/>
				}
				input={{ value: "", onValueChange: () => {} }}
				action={<ChatComposerSendButton disabled />}
			/>
		</div>
	);
}

createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<Pane />
	</TooltipProvider>,
);
