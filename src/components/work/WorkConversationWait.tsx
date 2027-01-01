import { type ReactNode, useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { ComposerFocus } from "@/components/agents/chat/ChatComposerShell";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { Button } from "@/components/ui/button";
import type { WorkListAgent } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { saidUnreachable } from "@/lib/platform/backendStatus";
import { useBackendStarting, usePreviousBackendStore, useReadAtBackendStart } from "@/lib/platform/previousBackend";
import { useComposerDrafts, writeFirstPlace } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { backendWaitWords, type ConversationWait, conversationWait, READ_DEADLINE_MS } from "@/lib/work/conversationWait";
import { workRowKeyOf } from "@/lib/work/agentInWork";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { workRowBox } from "@/lib/work/workRowBox";
import { writesToWorkTerminal } from "@/lib/work/writeWorkTerminal";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";

/** Whether `ms` passed since this showed, or since `from` last changed. */
function usePassed(ms: number, from: unknown): boolean {
	const [passed, setPassed] = useState<unknown>();
	useEffect(() => {
		const timer = setTimeout(() => setPassed(from), ms);
		return () => clearTimeout(timer);
	}, [ms, from]);
	return passed === from;
}

function words(wait: Exclude<ConversationWait, { is: "reading" }>): string {
	switch (wait.is) {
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
 * ask for it again. Without `profile`: a conversation no list holds yet.
 * While this computer's backend starts, a conversation there is being read. */
function useConversationWait(profile: string | undefined, onAgain?: () => void) {
	const list = directConversations();
	const { sources } = useSyncExternalStore(list.subscribe, list.getState);
	const [tries, setTries] = useState(0);
	const here = profile ?? LOCAL_BACKEND_PROFILE;
	// The time a read may take begins once its backend can answer.
	const late = usePassed(READ_DEADLINE_MS, `${tries} ${useBackendStarting(here)}`);
	const wait = conversationWait(sources, profile, late);
	const again = () => {
		setTries((tried) => tried + 1);
		list.again(profile);
		onAgain?.();
	};
	const starting = useReadAtBackendStart(here, wait.is !== "reading", again);
	const ofServer = "server" in wait && wait.server !== undefined;
	return { wait: starting && !ofServer ? ({ is: "reading" } as const) : wait, again };
}

/** Either the conversation list or the backend check can notice an outage first.
 * Subscribe only to this computer's answer and its display name, not every message. */
export function useUnreachableComputer(profile: string | undefined) {
	const backend = useBackendCompatibilityStore(saidUnreachable(profile));
	const starting = useBackendStarting(profile);
	const list = directConversations();
	const away = useSyncExternalStore(list.subscribe, () => {
		if (!profile) return undefined;
		const source = list.getState().sources.find((each) => each.profile === profile);
		if (!backend && (starting || source?.state !== "unreachable")) return undefined;
		// null means unreachable without a server name, including this computer.
		return source?.server ?? null;
	});
	return { unreachable: away !== undefined, server: away ?? undefined };
}

/** Keep the box at the foot of the column even when we can't tell what's here. */
export function WorkConversationEmpty({ profile }: { profile: string }) {
	const { unreachable } = useUnreachableComputer(profile);
	return <PaneEmptyState title={unreachable ? null : t("work.conversation.nothingYet")} />;
}

/** Before a direct conversation exists, the first draft and the provider's
 * own prompt share the same composer shell. Focus the one that opens. */
export function WorkFirstBox({ agent: { app, profile, id }, work, write }: {
	agent: WorkListAgent;
	work(startMessage?: () => void): ReactNode;
	write(terminal: boolean): ReactNode;
}) {
	const { runtime } = useNativeAgentResponseState(app);
	// A terminal reached directly over SSH has no backend history to wait for.
	const terminal = writesToWorkTerminal(app);
	const finding = useFindWorkConversation(profile, id, terminal);
	const key = workRowKeyOf(app);
	// Restore a Work draft on row entry. Once chosen, keep its destination
	// even if the session switches from Chat to Terminal while typing.
	const [writing, setWriting] = useState<boolean>(() =>
		useComposerDrafts.getState().drafts.get(writeFirstPlace(profile, id))?.directOnly ?? false,
	);
	const requested = useWorkConversationStore((state) => state.compose === key);
	const focus = useCallback((field: HTMLTextAreaElement) => {
		const store = useWorkConversationStore.getState();
		if (store.compose !== key) return;
		field.focus();
		store.composerFocused(key);
	}, [key]);
	if (finding) return <WorkConversationWait profile={profile} onAgain={finding} />;
	const chat = agentSessionWindowTarget(app)?.kind === "chat";
	const startMessage = () => {
		setWriting(true);
		useWorkConversationStore.getState().requestComposer(key);
	};
	const showSession = !writing && workRowBox({ written: false, app }, runtime) === "agentWork";
	return (
		<ComposerFocus.Provider value={requested ? focus : undefined}>
			{showSession ? work(chat ? startMessage : undefined) : write(terminal)}
		</ComposerFocus.Provider>
	);
}

/** Missing from the recent page does not mean this agent has never written.
 * Each new page rejoins Work's rows. Finding a match unmounts this reader. */
function useFindWorkConversation(profile: string, agentId: string, terminal: boolean) {
	const list = directConversations();
	// A new status or another host's messages need not render a running
	// session again. Only a known incomplete list needs this wait.
	const source = useSyncExternalStore(list.subscribe, () =>
		terminal ? undefined : list.getState().sources.find((each) => each.profile === profile && each.next),
	);
	const workspace = source && list.workspaceOf(profile);
	const [absent, setAbsent] = useState<{ workspace: typeof workspace; agentId: string }>();
	const [tries, retry] = useState(0);
	const first = absent?.agentId === agentId && absent.workspace === workspace;
	const cursor = source?.state === "ready" && !first ? source.next : undefined;
	useEffect(() => {
		if (!cursor) return;
		if (!workspace?.directWith) {
			void list.more(profile);
			return;
		}
		let selected = true;
		void list.findWith(profile, agentId)?.then((missing) => {
			if (selected && missing) setAbsent({ workspace, agentId });
		});
		return () => { selected = false; };
	}, [list, profile, agentId, workspace, cursor, tries]);
	return source && !first ? () => retry((count) => count + 1) : undefined;
}

/** In place of a conversation that is not read (#2651): that it is being
 * read, and, once that will not end by itself, why in plain words with the
 * way to try again. "Reading…" never stays. */
export function WorkConversationWait({ profile, onAgain }: { profile?: string; onAgain?: () => void }) {
	const { wait, again } = useConversationWait(profile, onAgain);
	const isLocal = profile === undefined || profile === LOCAL_BACKEND_PROFILE;
	const updatingData = usePreviousBackendStore(
		({ shown }) => isLocal && shown.updatingData,
	);
	if (
		updatingData &&
		(wait.is === "reading" ||
			wait.is === "late" ||
			((wait.is === "unreachable" || wait.is === "busy") && wait.server === undefined))
	) {
		return <PaneEmptyState role="status" title={t("common.backend.updatingData")} />;
	}
	if (wait.is === "reading") return <PaneEmptyState role="status" title={t("work.conversation.reading")} />;
	if (wait.is === "busy") return <PaneEmptyState role="status" title={words(wait)} />;
	return (
		<PaneEmptyState
			role="status"
			title={words(wait)}
			action={
				<Button type="button" size="sm" variant="outline" className="text-foreground" onClick={again}>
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
	if (wait.is !== "unreachable") return null;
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
