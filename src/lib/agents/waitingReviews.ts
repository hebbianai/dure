import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { answerReview, readWaitingReviews, type WaitingReview } from "@/lib/ipc/dureProjects";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

let refreshAfterSave: (() => void) | undefined;

/** A successful change can immediately hand the question to another reader. */
export function refreshWaitingReviews() {
	refreshAfterSave?.();
}

/** The main window refreshes the backend catalog once for the app. Each
 * pass covers every conversation, including ones nobody has open. */
export function installWaitingReviews() {
	let disposed = false;
	let reading: symbol | undefined;
	let unsupported: string | null | undefined;
	const refresh = async (afterSave = false) => {
		const { profiles, localBackend } = useBackendCompatibilityStore.getState();
		const version = localBackend && "version" in localBackend ? localBackend.version : null;
		if (unsupported === version || (!afterSave && (reading || document.visibilityState === "hidden"))) return;
		const before = useAgentAttention.getState().waitingReviews;
		// An in-flight list from before a save can no longer describe the reader.
		const pass = Symbol();
		reading = pass;
		try {
			const questions = await readWaitingReviews(profiles);
			if (disposed || reading !== pass) return;
			// The transport can refuse a local capability the catalog did not
			// name. Do not retry it on every pass over the same release.
			unsupported = questions === undefined ? version : undefined;
			// Never restore a question answered while this read was in flight.
			if (before === useAgentAttention.getState().waitingReviews && (before.length || questions?.length))
				useAgentAttention.setState({ waitingReviews: questions ?? [] });
		} catch {
			// A failed read says nothing about which questions are still open.
		} finally {
			if (reading === pass) reading = undefined;
		}
	};
	const afterSave = () => void refresh(true);
	refreshAfterSave = afterSave;
	const stop = useBackendCompatibilityStore.subscribe((state, previous) => {
		if (state.profiles !== previous.profiles) void refresh();
	});
	if (useBackendCompatibilityStore.getState().profiles.length) void refresh();
	return () => {
		disposed = true;
		if (refreshAfterSave === afterSave) refreshAfterSave = undefined;
		stop();
	};
}

export async function answerWaitingReview(question: WaitingReview, reason?: string) {
	const moved = await answerReview(question, reason === undefined ? { answer: "yes" } : { answer: "not-yet", reason });
	useAgentAttention.setState(({ waitingReviews }) => ({
		waitingReviews: waitingReviews.flatMap((item) => {
			if (item.id !== question.id || item.head !== question.head ||
				!sameDureBackendRouteAuthority(item.authority, question.authority)) return item;
			return moved ? { ...moved.question, canAnswer: item.canAnswer } : [];
		}),
	}));
	return moved;
}
