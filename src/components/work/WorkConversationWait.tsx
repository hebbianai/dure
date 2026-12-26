import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { backendWaitWords, type ConversationWait, conversationWait, READ_DEADLINE_MS } from "@/lib/work/conversationWait";

/** Whether `ms` passed since this showed, or since `from` last changed. */
function usePassed(ms: number, from: unknown): boolean {
	const [passed, setPassed] = useState<unknown>();
	useEffect(() => {
		const timer = setTimeout(() => setPassed(from), ms);
		return () => clearTimeout(timer);
	}, [ms, from]);
	return passed === from;
}

function words(wait: Exclude<ConversationWait, { is: "reading" | "waiting" }>): string {
	switch (wait.is) {
		case "storage":
			return t(wait.server === undefined ? "team.notice.hostingStorage" : "team.notice.serverStorage");
		case "busy":
		case "unreachable":
			return backendWaitWords(wait.is, wait.server);
		case "old":
			return t("team.notice.serverUpdate");
		case "late":
			return t("work.conversation.notRead");
	}
}

/** What a conversation of the backend `profile` waits for, and the way to
 * ask for it again. Without `profile`: a conversation no list holds yet. */
function useConversationWait(profile: string | undefined, onAgain?: () => void) {
	const list = directConversations();
	const { sources } = useSyncExternalStore(list.subscribe, list.getState);
	const [tries, setTries] = useState(0);
	const late = usePassed(READ_DEADLINE_MS, tries);
	return {
		wait: conversationWait(sources, profile, late),
		again() {
			setTries((tried) => tried + 1);
			list.again(profile);
			onAgain?.();
		},
	};
}

/** In place of a conversation that is not read (#2651): that it is being
 * read, and, once that will not end by itself, why in plain words with the
 * way to try again. "Reading…" never stays. */
export function WorkConversationWait({ profile, onAgain }: { profile?: string; onAgain?: () => void }) {
	const { wait, again } = useConversationWait(profile, onAgain);
	const isLocal = profile === undefined || profile === "local";
	const updatingData = usePreviousBackendStore(
		({ shown }) => isLocal && shown.updatingData,
	);
	const againRef = useRef(again);
	againRef.current = again;
	const wasUpdatingData = useRef(updatingData);
	useEffect(() => {
		const finishedUpgrade = wasUpdatingData.current && !updatingData;
		wasUpdatingData.current = updatingData;
		if (finishedUpgrade && wait.is !== "reading") {
			againRef.current();
		}
	}, [updatingData, wait.is]);
	if (
		updatingData &&
		(wait.is === "reading" ||
			wait.is === "waiting" ||
			wait.is === "late" ||
			((wait.is === "unreachable" || wait.is === "busy") && wait.server === undefined))
	) {
		return <PaneEmptyState role="status" title={t("common.backend.updatingData")} />;
	}
	if (wait.is === "waiting") return null;
	if (wait.is === "reading") return <PaneEmptyState role="status" title={t("work.conversation.reading")} />;
	if (wait.is === "busy") return <PaneEmptyState role="status" title={words(wait)} />;
	return (
		<PaneEmptyState
			role="status"
			title={words(wait)}
			action={
				<Button type="button" size="sm" variant="outline" onClick={again}>
					{t("common.retry")}
				</Button>
			}
		/>
	);
}

/** Over the box of a conversation that was read: its backend can't be reached
 * now, so what shows is what was read before, with the way to try again. */
export function WorkConversationAway({ profile, onAgain }: { profile: string; onAgain?: () => void }) {
	const { wait, again } = useConversationWait(profile, onAgain);
	if (wait.is === "busy") return (
		<p role="status" className="mx-4 mb-2 text-meta text-muted-foreground [overflow-wrap:anywhere]">{words(wait)}</p>
	);
	if (wait.is !== "unreachable" && wait.is !== "storage") return null;
	return (
		<ChatAlert
			tone="warn"
			role="status"
			className="mx-4 mb-2"
			action={
				<Button type="button" size="xs" variant="ghost" onClick={again}>
					{t("common.retry")}
				</Button>
			}
		>
			{words(wait)}
		</ChatAlert>
	);
}
