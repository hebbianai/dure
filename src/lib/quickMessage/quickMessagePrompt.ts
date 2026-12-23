// The quick message box's way to an agent whose box in Work is the agent's
// own composer (#3098): a terminal agent's conversation, which takes a
// prompt, or a Chat agent's, which its session sends. The box's host
// (quickMessageHost.ts) keeps no composer of its own. While the box is open
// with such an agent chosen, the main window runs that agent's composer with
// nothing drawn (QuickMessagePromptSender.tsx, QuickMessageChatSender.tsx)
// and hands the host what it says and its Send. The draft is the composer's
// own, in the app's chat drafts, so the pane, Work and the box show one.
import { create } from "zustand";
import {
	type AgentChatDraft,
	type AgentChatDraftIdentity,
	agentChatDraftKey,
	EMPTY_CHAT_DRAFT,
} from "@/lib/agents/chat/agentChatDraftStoreSlice";
import {
	nativeAgentChatDraftIdentity,
	nativeAgentChatOwnerKey,
	nativeAgentChatRefreshCursor,
} from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatComposerReason, nativeAgentChatComposerState } from "@/lib/agents/chat/nativeAgentComposer";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import type { NativeAgentPromptSent } from "@/lib/agents/chat/nativeAgentDraft";
import type { LiveNativeConversationRecordV1 } from "@/lib/agents/nativeConversationView";
import { type DroppedFilePayload, draftFileBytes, draftFilesToAdd } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import type { QuickDraft, QuickFailure, QuickFileAdded } from "@/lib/quickMessage/quickMessageProtocol";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import type { Agent } from "@/types";

/** The app's agent a `prompt` recipient is. */
export interface QuickPromptAgent {
	/** Its id and its session: two backends may run one id (#3259). */
	agentId: string;
	sessionId: string;
	/** Where its composer keeps its draft. */
	draft: AgentChatDraftIdentity;
	/** The read of its conversation that shows whether Work has its composer
	 * (`quickPromptRead`); empty while its Host says nothing of that
	 * conversation for a moment, and for a Chat agent, which has no Host. */
	read: string;
	/** Its session takes files with a prompt. */
	files: boolean;
	/** A Chat agent: the composer is its Chat composer, which its session
	 * runs (QuickMessageChatSender.tsx). Absent for a terminal agent. */
	chat?: true;
}

/** The agent of a row whose column in Work can show the agent's own
 * composer for `record` (`workPromptRecord`), or with none the one the box
 * keeps while its Host says nothing of it for a moment (`workPromptAway`). */
export function quickPromptAgent(agent: Agent, record: LiveNativeConversationRecordV1 | undefined): QuickPromptAgent {
	return {
		agentId: agent.id,
		sessionId: agent.sessionId,
		draft: nativeAgentChatDraftIdentity(agent),
		read: record ? quickPromptRead(agent, record) : "",
		files: isHmuxPaneBinding(agent.runtimeBinding),
	};
}

/** The Chat agent of a row whose column in Work shows its Chat composer
 * (WorkConversation.tsx): the draft is that composer's, of the agent's
 * interaction session `profile`. `files`: its messages take files where it
 * runs. */
export function quickChatPromptAgent(
	agent: Agent,
	profile: AgentStructuredInteractionProfileV1,
	files: boolean,
): QuickPromptAgent {
	return {
		agentId: agent.id,
		sessionId: agent.sessionId,
		draft: {
			agentId: agent.id,
			backendProfileId: profile.backendProfileId,
			interactionSessionId: profile.interactionSessionId,
		},
		read: "",
		files,
		chat: true,
	};
}

/** Names one read of the agent's conversation as Work's column makes it: of
 * one owner, at one refresh of it (a turn the Host completed, work starting
 * or stopping). What a read showed of the composer holds until the next. */
export function quickPromptRead(agent: Agent, record: LiveNativeConversationRecordV1): string {
	return JSON.stringify([
		nativeAgentChatOwnerKey(agent),
		nativeAgentChatRefreshCursor({
			conversationId: record.source.conversationId,
			terminalEpoch: record.terminalEpoch,
			turnCompletedCount: record.runtime.turnCompletedCount,
			working: record.working,
		}),
	]);
}

/** What the agent's composer, run for the box, hands the host. */
export interface QuickPromptPort {
	/** The recipient it is the composer of. */
	row: string;
	/** The composer takes no prompt now, in its own words; empty where it has
	 * none for it, or has not read the conversation yet. Absent while Send is
	 * open. */
	held?: string;
	/** The draft's words `held` is said of, where it takes no prompt only for
	 * what they are (one of Dure's own commands, which is not sent as a
	 * message): its Send, asked for with other words in the draft, answers
	 * for those at the render that shows them. */
	heldForWords?: string;
	/** It has not read the conversation, or read nothing of it to show: it
	 * says nothing yet of whether it takes a prompt. */
	unread?: true;
	/** What it says of a send, or of files, that failed. */
	failure?: QuickFailure;
	/** What only Dure can do for the agent now, in the composer's words: the
	 * box shows that one line with a button that opens Dure on the agent. */
	inDure?: string;
	/** Only the agent's pane does it (one of Dure's own commands, which
	 * Work's column does not run): the button opens Dure on that pane. Else
	 * on the agent's row in Work, which answers what it waits for and shows
	 * what ended. */
	inDurePane?: true;
	/** A send is on its way, from here or from another of its surfaces. */
	sending: boolean;
	/** The composer's Send, of its draft as it is now. Nothing where it took
	 * no send. */
	submit(): Promise<NativeAgentPromptSent | undefined>;
	/** The person changed the draft: what it said of its files is over. */
	edited(): void;
}

interface QuickPromptStore {
	/** The recipient whose composer the box needs now. The host says so only
	 * while the box is open with it chosen. */
	wanted?: QuickPromptAgent & { row: string };
	/** That composer, once it runs. */
	port?: QuickPromptPort;
	/** Recipient → the read of its conversation at which Work showed no
	 * composer for it: the terminal alone. It opens in Dure until the next
	 * read. */
	none: Readonly<Record<string, string>>;
	want(wanted: (QuickPromptAgent & { row: string }) | undefined): void;
	hand(port: QuickPromptPort | undefined): void;
	/** Work shows no composer for `row` at `read`. */
	refuse(row: string, read: string): void;
}

/** What the host and the composer the main window runs for it tell each
 * other. One per window; only the window that keeps the host uses it. */
export const useQuickPrompt = create<QuickPromptStore>()((set) => ({
	none: {},
	want: (wanted) =>
		set((state) => {
			const now = state.wanted;
			if (
				wanted?.row === now?.row &&
				wanted?.agentId === now?.agentId &&
				wanted?.sessionId === now?.sessionId &&
				wanted?.chat === now?.chat
			) {
				return state;
			}
			// Another recipient's composer says nothing of this one, nor does the
			// one an agent had before it became a Chat agent.
			return { wanted, port: undefined };
		}),
	hand: (port) => set((state) => (port !== undefined && port.row !== state.wanted?.row ? state : { port })),
	refuse: (row, read) => set((state) => (state.none[row] === read ? state : { none: { ...state.none, [row]: read } })),
}));

/** The composer's draft of an agent, in `drafts` (the app's chat drafts). */
export function quickPromptDraftAt(
	drafts: Readonly<Record<string, Readonly<Record<string, AgentChatDraft>> | undefined>>,
	identity: AgentChatDraftIdentity,
): AgentChatDraft {
	return drafts[identity.agentId]?.[agentChatDraftKey(identity)] ?? EMPTY_CHAT_DRAFT;
}

/** The composer's own words for an agent it can't send to now: what it
 * says of a conversation with no runtime it knows. */
export function quickPromptUnavailable(): string {
	const composer = nativeAgentChatComposerState({ runtime: undefined, state: "unknown", sending: false, pending: [] });
	return nativeAgentChatComposerReason(composer)?.text ?? "";
}

/** The composer's own words for a draft on its way to another window with
 * its pane (ChatDraftMoveNotice): no composer takes an edit of it then. */
export function quickPromptMoving(name: string): string {
	return t("agents.chat.draftMovePending", { name });
}

/** Whether nothing says yet that the agent takes a prompt: its composer
 * does not run, or has not read the conversation. */
export function quickPromptSilent(port: QuickPromptPort | undefined): boolean {
	return !port || port.unread === true;
}

/** The agent's draft as the box shows it, with what its composer says of
 * Send. While nothing says yet that it takes a prompt (`quickPromptSilent`),
 * for the moment that takes, the box is told nothing of Send: a Send asked
 * for then waits in the host for the composer's word (quickMessageHost.ts),
 * so a person who types and presses Enter as the box comes up loses
 * neither. Not where the box `lost` a composer that had said: one that is
 * gone, or reads the conversation of a terminal started again. Send is off
 * then in the composer's words for an agent it can't send to. What only Dure
 * can do (`inDure`) is told once the composer says something, and by it. */
export function quickPromptDraft(
	draft: AgentChatDraft,
	{
		fileId,
		port,
		lost = false,
	}: { fileId(file: DroppedFilePayload): string; port: QuickPromptPort | undefined; lost?: boolean },
): QuickDraft {
	const says = lost || quickPromptSilent(port) ? undefined : port;
	const held = lost ? quickPromptUnavailable() : says?.held;
	return {
		body: draft.text,
		files: draft.attachments.map((file) => ({
			id: fileId(file),
			fileName: file.fileName,
			// The composer keeps a file's name and bytes; its prompt names it.
			mediaType: "",
			bytes: draftFileBytes(file),
		})),
		sending: port?.sending === true,
		...(held === undefined ? {} : { held }),
		...(held !== undefined && says?.heldForWords !== undefined ? { heldForWords: says.heldForWords } : {}),
		...(port?.failure ? { failure: port.failure } : {}),
		...(says?.inDure ? { inDure: says.inDure } : {}),
	};
}

/** The box's files as the agent's draft takes them, under the draft's limits
 * (which throw), each `named` by the box's own id unless the draft has one
 * such. */
export function quickPromptFilesToAdd(
	current: readonly DroppedFilePayload[],
	added: readonly QuickFileAdded[],
	idOf: (file: DroppedFilePayload) => string,
): { files: DroppedFilePayload[]; named: [DroppedFilePayload, string][] } {
	const files = draftFilesToAdd(
		current,
		added.map(({ fileName, dataB64 }): DroppedFilePayload => ({ fileName, dataB64 })),
	);
	const used = new Set(current.map(idOf));
	const named = files.flatMap((file, at): [DroppedFilePayload, string][] => {
		const id = added[at]?.id;
		return id === undefined || used.has(id) ? [] : [[file, id]];
	});
	return { files, named };
}
