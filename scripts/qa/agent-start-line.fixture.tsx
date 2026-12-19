// The line at the window's top about an agent that New agent is starting, and
// the agent list beside it (#2617), over the canned backend of
// `pnpm ui:capture`. `?scene=` picks what the app's journal of starts holds:
// `starting` (the default) has one just begun; `worktree` one that makes a
// worktree; `first-chat` a Claude Chat after ten seconds; `server` the same on
// an SSH Host with a long name; `room` one refused for want of room; `late`
// one that failed after minutes, beside the next start. `?lang=ko` reads it in
// Korean.
import { createRoot } from "react-dom/client";
import { QuickDispatchNotices } from "@/components/agents/quickDispatch/QuickDispatchNotices";
import { WorkList } from "@/components/work/WorkList";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import {
	beginQuickDispatchIntent,
	failQuickDispatchIntent,
	type NewQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { ensureLangLoaded, type Lang, setLang } from "@/lib/i18n";
import { useStore } from "@/store";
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

const SCENES: Record<string, () => Promise<unknown>> = {
	starting: () => beginQuickDispatchIntent(request()),
	worktree: () => beginQuickDispatchIntent(request({ useWorktree: true })),
	"first-chat": () => ago(1, () => beginQuickDispatchIntent(request())),
	server: () => ago(1, () => beginQuickDispatchIntent(request(onServer))),
	room: () => {
		const code = "claude_conversation_runtime_no_room";
		const detail = "Claude's chat runtime needs 308 MB in this host's home, and 205 MB is free.";
		return fail(onServer, Object.assign(new Error(code), { details: { errorCode: code, detail } }), code);
	},
	late: async () => {
		const message = lang === "ko" ? "백엔드에 연결할 수 없습니다." : "The backend on that computer can't be reached.";
		await fail(onServer, new Error(message), "agent_run_transport_failed");
		await beginQuickDispatchIntent(request());
	},
};

await ensureLangLoaded(lang);
setLang(lang);
localStorage.removeItem("dure:quick-dispatch-intents:v1");
useStore.setState({
	sshHosts: [{ id: "h1", name: HOST, host: "10.0.0.1", port: 22, user: "dev", auth: "auto" }],
});
await SCENES[scene]?.();

const container = document.getElementById("root");
if (container) {
	createRoot(container).render(
		<div className="relative flex h-screen text-foreground">
			<WorkList className="w-64 shrink-0 bg-sidebar" />
			<div className="min-w-0 flex-1 bg-background" />
			<QuickDispatchNotices dialogOpen={false} />
		</div>,
	);
}
