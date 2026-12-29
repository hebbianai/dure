import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { answerReview, readWaitingReviews, type WaitingReview } from "@/lib/ipc/dureProjects";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

/** The main window refreshes the backend catalog once for the app. Each
 * pass covers every conversation, including ones nobody has open. */
export function installWaitingReviews() {
	let disposed = false;
	let reading = false;
	let unsupported: string | null | undefined;
	const refresh = async () => {
		const { profiles, localBackend } = useBackendCompatibilityStore.getState();
		const version = localBackend && "version" in localBackend ? localBackend.version : null;
		if (reading || unsupported === version || document.visibilityState === "hidden") return;
		const before = useAgentAttention.getState().waitingReviews;
		reading = true;
		try {
			const questions = await readWaitingReviews(profiles);
			if (disposed) return;
			// The transport can refuse a local capability the catalog did not
			// name. Do not retry it on every pass over the same release.
			unsupported = questions === undefined ? version : undefined;
			// Never restore a question answered while this read was in flight.
			if (before === useAgentAttention.getState().waitingReviews && (before.length || questions?.length))
				useAgentAttention.setState({ waitingReviews: questions ?? [] });
		} catch {
			// A failed read says nothing about which questions are still open.
		} finally {
			reading = false;
		}
	};
	const stop = useBackendCompatibilityStore.subscribe((state, previous) => {
		if (state.profiles !== previous.profiles) void refresh();
	});
	if (useBackendCompatibilityStore.getState().profiles.length) void refresh();
	return () => {
		disposed = true;
		stop();
	};
}

export async function answerWaitingReview(question: WaitingReview, reason?: string) {
	await answerReview(question, reason === undefined ? { answer: "yes" } : { answer: "not-yet", reason });
	useAgentAttention.setState(({ waitingReviews }) => ({
		waitingReviews: waitingReviews.filter((item) => item.id !== question.id || item.head !== question.head ||
			!sameDureBackendRouteAuthority(item.authority, question.authority)),
	}));
}
