// What the Work screen shows in place of a conversation it has not read
// (#2651): that it is reading, and once that will not end by itself, why.
// "Reading…" never stays.
import { t } from "@/lib/i18n";
import { BACKEND_WAIT_MS, type BackendWait } from "@/lib/ipc/dureBackend";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";

/** How long a conversation may be read before the view says it could not. */
export const READ_DEADLINE_MS = BACKEND_WAIT_MS;

export function backendWaitWords(wait: Exclude<BackendWait, "waiting">, server?: string): string {
	if (wait === "busy") return server === undefined
		? t("work.conversation.busyHere")
		: t("work.conversation.busyServer", { server });
	return server === undefined
		? t("agents.quickDispatch.unreachableHere")
		: t("work.conversation.unreachable", { server });
}

export type ConversationWait =
	| { is: "reading" }
	| { is: "waiting" }
	/** Its backend can't be reached. `server` is the person's name for it;
	 * absent for this computer's. */
	| { is: "unreachable" | "busy" | "storage"; server?: string }
	/** Its server is from before it kept conversations. */
	| { is: "old" }
	/** Read for longer than the deadline, and nothing says why. */
	| { is: "late" };

/** What to say of the conversation of the backend `profile`; without one, of
 * a conversation no backend's list holds yet. `late`: it was read for longer
 * than `READ_DEADLINE_MS`. */
export function conversationWait(
	sources: DirectConversationsState["sources"],
	profile: string | undefined,
	late: boolean,
): ConversationWait {
	const its = profile === undefined ? sources : sources.filter((each) => each.profile === profile);
	const away = its.find(({ state }) => state === "unreachable");
	if (away) return { is: "unreachable", ...(away.server === undefined ? {} : { server: away.server }) };
	for (const { state, server } of its)
		if (state === "busy" || state === "storage") return { is: state, server };
	if (its.some(({ state }) => state === "waiting")) return { is: "waiting" };
	if (profile !== undefined && its.some(({ state }) => state === "old")) return { is: "old" };
	return late ? { is: "late" } : { is: "reading" };
}
