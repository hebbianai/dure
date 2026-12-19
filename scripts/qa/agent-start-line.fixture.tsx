// The line at the window's top about an agent that New agent is starting, and
// the agent list beside it (#2617), over the canned backend of
// `pnpm ui:capture`. `?scene=` picks what the app's journal of starts holds:
// `starting` (the default) has one just begun; `worktree` one that makes a
// worktree; `first-chat` a Claude Chat after ten seconds; `server` the same on
// an SSH Host with a long name; `several` three at once; `list` one while other
// agents are in the list, its line closed; `room` one refused for want of room;
// `late` one that failed after minutes, beside the next start. From the eighth
// second on, `download` shows one whose download goes on, `download-there` the
// same on the SSH Host, `download-unsized` one of unknown size, `downloads` two
// that wait for the same one, and `download-ended` one whose download is over
// or whose process is gone. `?lang=ko` reads it in Korean.
import { createRoot } from "react-dom/client";
import { QuickDispatchNotices } from "@/components/agents/quickDispatch/QuickDispatchNotices";
import { WorkList } from "@/components/work/WorkList";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import {
	beginQuickDispatchIntent,
	failQuickDispatchIntent,
	type NewQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { watchStartDownload } from "@/lib/agents/quickDispatch/startWait";
import { ensureLangLoaded, type Lang, setLang } from "@/lib/i18n";
import { useStore } from "@/store";
import type { Agent } from "@/types";
import "@/index.css";

const query = new URLSearchParams(location.search);
const scene = query.get("scene") ?? "starting";
const lang = (query.get("lang") ?? "en") as Lang;
const HOST = "build-box.eu-west-1.example.internal";

const request = (over: Partial<NewQuickDispatchIntent> = {}): NewQuickDispatchIntent => ({
	promptText: "Say hello",
	attachmentPaths: [],
	projectId: "app",
	providerId: "claude",
	accountId: null,
	model: null,
	effort: null,
	typedName: null,
	useWorktree: false,
	...over,
});
const onServer = {
	remoteTarget: { hostId: "h1", path: "/srv/app", host: "10.0.0.1", port: 22, user: "dev", registrationGeneration: null, sshConfigAlias: null },
};
const minutesAgo = (minutes: number) => Date.now() - minutes * 60_000;

/** Runs `change` as if it were `minutes` ago. */
async function ago<T>(minutes: number, change: () => Promise<T>): Promise<T> {
	const now = Date.now;
	const then = minutesAgo(minutes);
	Date.now = () => then;
	try {
		return await change();
	} finally {
		Date.now = now;
	}
}

async function fail(over: Partial<NewQuickDispatchIntent>, cause: unknown, code: string) {
	const { intentId } = await ago(4, () => beginQuickDispatchIntent(request(over)));
	const message = quickDispatchFailureMessage(cause, over.remoteTarget ? HOST : null);
	await failQuickDispatchIntent(intentId, { code, message, atMs: Date.now() });
}

/** A start whose backend answers with these megabytes, one after the other. */
async function downloading(
	{ arrived = [120, 138, 155], total = 291 }: { arrived?: (number | null)[]; total?: number | null } = {},
	over: Partial<NewQuickDispatchIntent> = {},
) {
	const { intentId } = await ago(1, () => beginQuickDispatchIntent(request(over)));
	let asked = 0;
	watchStartDownload(
		intentId,
		() => ({ target: { source: "local" } }) as never,
		async () => {
			const megabytes = arrived[Math.min(asked++, arrived.length - 1)];
			if (megabytes === null) return {};
			const size = total === null ? {} : { totalBytes: total * 1024 ** 2 };
			return { waitingFor: { kind: "claude_chat_runtime", receivedBytes: megabytes * 1024 ** 2, ...size } };
		},
	);
}

const SCENES: Record<string, () => Promise<unknown>> = {
	download: () => downloading(),
	"download-there": () => downloading({}, onServer),
	"download-unsized": () => downloading({ total: null }),
	"download-ended": () => downloading({ arrived: [288, null] }),
	downloads: async () => {
		await downloading();
		await downloading();
	},
	starting: () => beginQuickDispatchIntent(request()),
	worktree: () => beginQuickDispatchIntent(request({ useWorktree: true })),
	"first-chat": () => ago(1, () => beginQuickDispatchIntent(request())),
	server: () => ago(1, () => beginQuickDispatchIntent(request(onServer))),
	several: async () => {
		await beginQuickDispatchIntent(request());
		await ago(1, () => beginQuickDispatchIntent(request(onServer)));
		await beginQuickDispatchIntent(request({ providerId: "codex" }));
	},
	list: () => ago(1, () => beginQuickDispatchIntent(request(onServer))),
	room: () => {
		const code = "claude_conversation_runtime_no_room";
		const detail = "Claude's chat runtime needs 308 MB in this host's home, and 205 MB is free.";
		return fail(onServer, Object.assign(new Error(code), { details: { errorCode: code, detail } }), code);
	},
	late: async () => {
		const code = "agent_run_outcome_unknown";
		// As src/lib/ipc/dureAgentRun.ts throws it when the server goes away.
		const details = { applyCode: "backend_transport_eof", statusCode: "backend_transport_unavailable" };
		await fail(onServer, Object.assign(new Error(code), { code, details }), code);
		await beginQuickDispatchIntent(request());
	},
};

await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
localStorage.removeItem("dure:quick-dispatch-intents:v1");
useStore.setState({
	sshHosts: [{ id: "h1", name: HOST, host: "10.0.0.1", port: 22, user: "dev", auth: "auto" }],
	...(scene === "list"
		? {
				projects: [{ id: "app", name: "app", path: "/app", kind: "local", isRepo: true }],
				agents: ["fix-the-sidebar", "update-the-docs"].map((name) => ({
					id: name,
					name,
					provider: "claude",
					projectId: "app",
					sessionId: `s-${name}`,
				})) as Agent[],
			}
		: {}),
});
await SCENES[scene]?.();

const container = document.getElementById("root");
if (container) {
	createRoot(container).render(
		<div className="flex h-screen text-foreground">
			<WorkList className="w-64 shrink-0 bg-sidebar" />
			<main className="relative min-w-0 flex-1 bg-background">
				{scene !== "list" && <QuickDispatchNotices dialogOpen={false} />}
			</main>
		</div>,
	);
}
