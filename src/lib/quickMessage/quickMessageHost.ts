// The main window's half of the quick message box (#3098). The box is a small
// floating window that reaches no backend; this window holds the one draft
// and the one Send, Work's own (useComposerDrafts, sendComposerDraft,
// sendWriteFirstDraft), and tells the box what to show. An agent whose box
// in Work is its own composer keeps its draft there (the app's chat drafts)
// and is sent to by that composer, which this window runs for the box
// (quickMessagePrompt.ts). The window that shows the app's alerts keeps it,
// beside the menu bar item (alertingWindowServices.ts).
import type { AgentChatDraft } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type { NativeAgentPromptSent } from "@/lib/agents/chat/nativeAgentDraft";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { isTauri } from "@/lib/ipc/core";
import { onQuickMessageIntent, quickMessageHide, quickMessagePublish } from "@/lib/ipc/quickMessage";
import { openQuickConversations, type QuickConversations } from "@/lib/quickMessage/quickMessageConversation";
import {
	chosenTarget,
	type QuickTarget,
	quickDraft,
	quickQuote,
	quickFilesToAdd,
} from "@/lib/quickMessage/quickMessageModel";
import {
	type QuickPromptAgent,
	quickPromptDraft,
	quickPromptDraftAt,
	quickPromptFilesToAdd,
	quickPromptMoving,
	quickPromptSilent,
	useQuickPrompt,
} from "@/lib/quickMessage/quickMessagePrompt";
import {
	type QuickFileAdded,
	type QuickMessageIntent,
	type QuickMessageState,
	type QuickOpening,
	quickWordsAfter,
} from "@/lib/quickMessage/quickMessageProtocol";
import {
	followQuickTargets,
	openAgentPane,
	openNewAgent,
	readQuickTargets,
} from "@/lib/quickMessage/quickMessageWork";
import { disposableListener } from "@/lib/platform/disposableListener";
import { type DraftPlace, draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { sendComposerDraft } from "@/lib/team/composerSend";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { messageQuote } from "@/lib/team/messageQuote";
import { nameInWords } from "@/lib/team/principalLine";
import { conversationKey, type TeamDraftFile, type TeamNotice, type TeamOutcome } from "@/lib/team/teamModel";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { sendWriteFirstDraft } from "@/lib/work/sendWriteFirst";
import { useStore } from "@/store";

/** What a post the device keeps says in the box, which lists no kept posts:
 * its words went from the box and go again once the host answers. */
const KEPT: TeamNotice = { reason: "not_sent" };
const UNREACHED = async (): Promise<TeamOutcome> => ({ taken: false, notice: { reason: "unavailable" } });

interface QuickMessageHostDeps {
	/** Whether a native side is there to show the box. */
	available?: () => boolean;
	publish?: (state: QuickMessageState) => Promise<void>;
	onIntent?: (heard: (intent: QuickMessageIntent) => void) => Promise<() => void>;
	/** Hides the box; `handedOver` when this window came forward in its
	 * place and keeps the front. */
	hide?: (handedOver: boolean) => Promise<void>;
	/** Work's rows as the box's recipients, as the app holds them now.
	 * `chosen` is the one the box writes to: an agent whose own composer it
	 * was offered stays so while its Host only says nothing of it. */
	read?: (chosen?: string) => readonly QuickTarget[];
	/** Calls `changed` whenever what `read` reads may have changed, until the
	 * returned function is called. */
	follow?: (changed: () => void) => () => void;
	/** The workspace of a backend, to write into its conversations. */
	conversations?: (profile: string) => QuickConversations | undefined;
	/** The client a backend's workspace is reached by now. */
	clientOf?: (profile: string) => unknown;
	sendFirst?: typeof sendWriteFirstDraft;
	/** Brings this window forward and opens a row in Work; done once it is
	 * in front. */
	openRow?: typeof openWorkRow;
	/** Brings this window forward and shows the agent's pane, a new one where
	 * it has none; done once it is in front. Says whether there was a pane
	 * to show or a place to open one. */
	openPane?: (agentId: string) => Promise<boolean>;
	/** Brings this window forward and opens Work's New box; done once it is
	 * in front. */
	newAgent?: () => Promise<void>;
	/** Runs a publish later, so a burst of changes sends one state. */
	defer?: (run: () => void) => void;
	/** Names this run of the host. */
	host?: string;
}

/** Keeps the box on the chosen recipient's draft and does what the person
 * asks in it, until the returned function is called. What it sends the box
 * is sent only when it changed, and only while the box is open. */
export function installQuickMessageHost({
	available = isTauri,
	publish = quickMessagePublish,
	onIntent = onQuickMessageIntent,
	hide = quickMessageHide,
	read = readQuickTargets,
	follow = followQuickTargets,
	conversations: openConversations = openQuickConversations,
	clientOf = (profile) => directConversations().workspaceOf(profile)?.client,
	sendFirst = sendWriteFirstDraft,
	openRow = openWorkRow,
	openPane = openAgentPane,
	newAgent = openNewAgent,
	defer = (run) => setTimeout(run, 0),
	host = crypto.randomUUID(),
}: QuickMessageHostDeps = {}): () => void {
	if (!available()) return () => undefined;
	let over = false;
	let open = false;
	/** The recipient last picked or sent to: in memory, for this run. */
	let last: string | undefined;
	let applied: QuickMessageState["applied"] = { from: "", seq: 0 };
	/** The box's last words had nobody to be kept for: the one they were for
	 * is no longer the one chosen. Only the box has them. Over at the next
	 * words it writes, or once the box takes another's. */
	let behind = false;
	let rev = 0;
	/** The last state sent before the box was shown this time. What the box
	 * does on that state or an older one, it does to what the last showing
	 * left it, which the draft may no longer be. */
	let since = 0;
	/** The showing the box last said it opened for: each state names it, so
	 * the box knows the answer to its showing from a state sent before it. */
	let showing: QuickOpening | undefined;
	let sent: string | undefined;
	let pending = false;
	/** A state is on its way to the box; `again` sends one more after it. */
	let publishing = false;
	let again = false;
	let following: (() => void) | undefined;
	/** The workspace written into while one of its conversations is chosen. */
	let held: { profile: string; conversations: QuickConversations; read?: string; stop: () => void } | undefined;
	/** The `prompt` recipient whose composer was asked to send and has not
	 * answered: its draft is on its way, as the box shows it. */
	let going: string | undefined;
	/** The `prompt` recipient whose composer has said, since the box had it
	 * chosen, whether it takes a prompt. Silent after that, it is one the
	 * box lost, and Send is off in the composer's words (`quickPromptDraft`). */
	let stood: string | undefined;
	/** The `prompt` recipient the box asked to send to before their composer
	 * had said whether it takes a prompt, as when the box just came up: the
	 * draft is on its way, and goes once the composer says it does (`send`). */
	let wanted: string | undefined;
	/** The showing that Send was pressed in (`sendPrompt`). */
	let wantedIn: QuickOpening | undefined;
	/** The words of the chosen recipient's draft that the box's own words
	 * stand on, as far as this window knows: what the last state told the
	 * box, or what the box's own last write left there. */
	let known: { id: string; text: string } | undefined;
	/** The first state that tells the box of words in that draft which the box
	 * did not write: its composer returned a send to the draft, or the person
	 * typed in Dure. What the box typed on a state before this one, it typed
	 * without them (`typedBefore`). */
	let foreign = 0;
	/** What the box says of a post the device keeps, by recipient. */
	const kept = new Map<string, TeamNotice>();
	const ids = new WeakMap<TeamDraftFile | DroppedFilePayload, string>();
	let files = 0;
	const fileId = (file: TeamDraftFile | DroppedFilePayload) => {
		let id = ids.get(file);
		if (id === undefined) {
			files += 1;
			id = `file-${files}`;
			ids.set(file, id);
		}
		return id;
	};

	const current = () => {
		const targets = read(last);
		const target = chosenTarget(targets, last);
		// One gone, or only Work writes to now, is not chosen when it comes
		// back: the person picks again. An agent whose Host only says nothing
		// of it for a moment is neither: the list keeps it (`read`).
		if (!target) last = undefined;
		return { targets, target };
	};

	const release = () => {
		held?.stop();
		held?.conversations.stop();
		held = undefined;
	};
	/** Holds the chosen conversation's workspace while the box is open. */
	const hold = (target: QuickTarget | undefined) => {
		if (!open || !target?.conversation) return release();
		const client = clientOf(target.profile);
		if (held && (held.profile !== target.profile || held.conversations.client !== client)) release();
		if (!held && client !== undefined) {
			const conversations = openConversations(target.profile);
			if (conversations) held = { profile: target.profile, conversations, stop: conversations.subscribe(sync) };
		}
		const key = String(conversationKey(target.conversation.organization, target.conversation.conversation));
		// Read once chosen: what its draft answers is shown before Send.
		if (held && held.read !== key) {
			held.read = key;
			void held.conversations.ready(target.conversation);
		}
	};

	/** The composer the main window runs for a `prompt` recipient, once it
	 * does. */
	const portOf = (target: QuickTarget) => {
		const { port } = useQuickPrompt.getState();
		return port?.row === target.recipient.id ? port : undefined;
	};
	const promptDraft = (prompt: QuickPromptAgent) => quickPromptDraftAt(useStore.getState().chatDrafts, prompt.draft);
	/** The agent's draft is on its way between this window and another: its
	 * composer takes no edit of it, and so neither does the box. */
	const promptMoving = (prompt: QuickPromptAgent) => useStore.getState().chatDraftMoves[prompt.agentId] !== undefined;

	/** The words of a recipient's draft, where its composer or Work keeps
	 * them. */
	const textOf = (target: QuickTarget) => {
		if (target.prompt) return promptDraft(target.prompt).text;
		return target.place ? draftAt(useComposerDrafts.getState(), target.place).body : undefined;
	};
	/** Takes the chosen recipient's words as they stand, which the state
	 * numbered `told` tells the box. Where they are not what the box's words
	 * stand on, another wrote them, and that state is the first to say so.
	 * Another recipient's words are no change of this one's. */
	const stands = (target: QuickTarget | undefined, told: number) => {
		const text = target && textOf(target);
		if (!target || text === undefined) {
			known = undefined;
			return;
		}
		const { id } = target.recipient;
		if (known?.id === id && known.text !== text) foreign = told;
		known = { id, text };
	};
	/** The box's own words went into the draft: what stands there is its. */
	const wrote = (target: QuickTarget) => {
		const text = textOf(target);
		known = text === undefined ? undefined : { id: target.recipient.id, text };
	};
	/** Whether the box typed its words on a state (`on`) from before another
	 * last changed the words of the draft: written, they would take that
	 * change away, as words a send returned to the draft, which are kept
	 * nowhere else by then. A change no state has told the box yet goes with
	 * the next one. The box's own writes are no such change, however many
	 * arrive on one state while it types. */
	const typedBefore = (target: QuickTarget, on: number) => {
		stands(target, rev + 1);
		return on < foreign;
	};

	const view = (target: QuickTarget) => {
		if (target.prompt) {
			const port = portOf(target);
			const silent = quickPromptSilent(port);
			if (!silent) stood = target.recipient.id;
			const lost = silent && stood === target.recipient.id;
			const draft = quickPromptDraft(promptDraft(target.prompt), { fileId, port, lost });
			return {
				...draft,
				...(going === target.recipient.id || wanted === target.recipient.id ? { sending: true } : {}),
				// Whichever composer the agent has, its draft is on its way to
				// another window: the box says so in that composer's words, once
				// the move has lasted (ChatComposerReason).
				...(promptMoving(target.prompt)
					? { readOnly: true as const, held: quickPromptMoving(target.recipient.name) }
					: {}),
			};
		}
		if (!target.place) return null;
		const draft = draftAt(useComposerDrafts.getState(), target.place);
		const there = held?.profile === target.profile ? held.conversations : undefined;
		const key = target.conversation && conversationKey(target.conversation.organization, target.conversation.conversation);
		const quote =
			draft.answers && key
				? quickQuote(messageQuote(there?.messages(key), draft.answers.seq), (author) => {
						// Only the viewer and the chosen agent write here. The list
						// can already name the agent before the directory includes it.
						return author === there?.viewer ? nameInWords(there.author(author)?.name) : target.recipient.name;
					})
				: undefined;
		return quickDraft(draft, { fileId, quote, notice: kept.get(target.recipient.id) });
	};

	// One state at a time, in order: a change while one goes sends one more
	// after it, so an older state never reaches the box after a newer one.
	const send = async () => {
		if (over || !open) return;
		if (publishing) {
			again = true;
			return;
		}
		const { targets, target } = current();
		hold(target);
		// The chosen agent's own composer runs while the box shows it.
		useQuickPrompt.getState().want(target?.prompt ? { ...target.prompt, row: target.recipient.id } : undefined);
		// A Send that waited for that composer goes once it says it takes one;
		// not where it says it takes none, or the one written to now is
		// another, or has no composer of their own any more.
		if (wanted !== undefined) {
			const waits = target?.prompt && target.recipient.id === wanted ? target : undefined;
			const port = waits && portOf(waits);
			if (!waits) wanted = undefined;
			else if (!quickPromptSilent(port)) {
				wanted = undefined;
				void sendPrompt(waits, wantedIn);
			}
		}
		const state: QuickMessageState = {
			host,
			rev: 0,
			...(showing ? { opening: showing } : {}),
			recipients: targets.map((each) => each.recipient),
			chosen: target?.recipient.id ?? null,
			draft: target ? view(target) : null,
			applied,
		};
		const signature = JSON.stringify(state);
		if (signature === sent) return;
		sent = signature;
		rev += 1;
		stands(target, rev);
		publishing = true;
		try {
			await publish({ ...state, rev });
		} catch (error) {
			sent = undefined;
			console.warn("[quick-message] could not tell the box what to show", error);
		} finally {
			publishing = false;
		}
		if (again) {
			again = false;
			void send();
		}
	};
	function sync() {
		if (over || !open || pending) return;
		pending = true;
		defer(() => {
			pending = false;
			void send();
		});
	}

	/** The box is shown: it is told what to show, and changes, until it
	 * closes. */
	const opens = () => {
		if (open) return;
		open = true;
		since = rev;
		const stops = [
			follow(sync),
			useComposerDrafts.subscribe(sync),
			// The draft of an agent's own composer, whether it takes an edit, and
			// what that composer says.
			useStore.subscribe((state, previous) => {
				if (state.chatDrafts !== previous.chatDrafts || state.chatDraftMoves !== previous.chatDraftMoves) sync();
			}),
			// What a composer says turns Send on in the box, or sends what waited
			// for it: told now, as the opening's answer is, and by no timer.
			useQuickPrompt.subscribe((state, previous) => {
				if (state.port !== previous.port) void send();
				else if (state.none !== previous.none) sync();
			}),
		];
		following = () => {
			for (const stop of stops) stop();
		};
	};
	const close = () => {
		open = false;
		following?.();
		following = undefined;
		release();
		useQuickPrompt.getState().want(undefined);
		stood = undefined;
		wanted = undefined;
		// Shown again, the box takes the draft as it stands then.
		known = undefined;
	};
	const hideBox = async (handedOver = false) => {
		close();
		try {
			await hide(handedOver);
		} catch (error) {
			console.warn("[quick-message] could not hide the box", error);
		}
	};
	/** Dure comes forward first and the box hides after, saying so: a box the
	 * person is still in gives the front back to the app it came over, and
	 * Dure's window may not have been told it has the focus yet. */
	const handOver = async (forward: () => Promise<void>, failed: string) => {
		try {
			await forward();
		} catch (error) {
			console.warn(`[quick-message] ${failed}`, error);
		}
		await hideBox(true);
	};

	/** Whether the box is still as it was when Send was pressed in its showing
	 * `from`, on `recipient`: only then does the end of that Send hide it. One
	 * picked while it went is the newer choice, and a box hidden while it went
	 * and shown again is a new showing, where the person may be writing the
	 * next: either stays, and is told the draft as it stands. */
	const sentFrom = (recipient: string, from: QuickOpening | undefined) => open && last === recipient && showing === from;

	/** Sends the chosen recipient's draft as Work's box does; `from` is the
	 * showing Send was pressed in. */
	const sendDraft = async (target: QuickTarget, from: QuickOpening | undefined) => {
		const { recipient, place, conversation } = target;
		if (!place) return;
		kept.delete(recipient.id);
		let outcome: Awaited<ReturnType<typeof sendFirst>>;
		if (conversation) {
			const there = held?.profile === target.profile ? held.conversations : undefined;
			const key = conversationKey(conversation.organization, conversation.conversation);
			outcome = await sendComposerDraft(place, {
				conversation: key,
				messages: () => there?.messages(key),
				post: there?.post ?? UNREACHED,
				...(there ? { ready: () => there.ready(conversation) } : {}),
			});
		} else if (target.agentId !== undefined) {
			outcome = await sendFirst(place, { profile: target.profile, agentId: target.agentId });
		}
		if (!outcome) return;
		if (outcome.taken) {
			if (sentFrom(recipient.id, from)) await hideBox();
			else sync();
			return;
		}
		// Work lists a post it keeps above its box; the box lists none.
		if (outcome.kept && conversation) kept.set(recipient.id, KEPT);
		sync();
	};

	/** Sends the chosen agent's draft by its own composer's Send; `from` is
	 * the showing Send was pressed in. */
	const sendPrompt = async (target: QuickTarget, from: QuickOpening | undefined) => {
		const port = portOf(target);
		// Its composer does not run yet, or a Send of it is on its way.
		if (!port || going !== undefined) return;
		// It takes no prompt now: the draft stays. Not where it said so only of
		// other words than the draft holds now (`heldForWords`): it has not
		// drawn these yet, and its Send answers for them once it has.
		const words = target.prompt && promptDraft(target.prompt).text;
		if (port.held !== undefined && (port.heldForWords === undefined || port.heldForWords === words)) return;
		let sent: NativeAgentPromptSent | undefined;
		going = target.recipient.id;
		try {
			sent = await port.submit();
		} catch (error) {
			console.warn("[quick-message] the agent's composer could not send", error);
		} finally {
			going = undefined;
		}
		if (sent === "sent" && sentFrom(target.recipient.id, from)) await hideBox();
		else sync();
	};

	/** Answers the box's edit: the state that carries the answer shows the
	 * draft as it stands after it, which the box follows. Words that had
	 * nobody to be kept for are answered as unwritten (`behind`); words not
	 * written for another's change of the draft as `refused`, which the box
	 * follows at once. */
	const edit = (intent: { from: string; seq: number }, refused = false) => {
		applied = {
			from: intent.from,
			seq: intent.seq,
			...(behind ? { unwritten: true as const } : {}),
			...(refused ? { refused: true as const } : {}),
		};
	};
	/** The chosen recipient, when the box still shows it. */
	const shown = (to: string) => {
		const { target } = current();
		return target?.recipient.id === to && target.place ? { target, place: target.place } : undefined;
	};
	/** The chosen recipient while its draft is not on its way: what goes is
	 * what the box showed at Send. */
	const idle = (to: string) => {
		const here = shown(to);
		return here && !draftAt(useComposerDrafts.getState(), here.place).sending ? here : undefined;
	};
	/** The chosen `prompt` recipient, when the box still shows it. */
	const shownPrompt = (to: string) => {
		const { target } = current();
		return target?.recipient.id === to && target.prompt ? { target, prompt: target.prompt } : undefined;
	};
	/** Changes the agent's draft where its composer keeps it, as that
	 * composer may: not while a send of it is on its way (what goes is what
	 * the box showed at Send), nor while it moves between windows. The box
	 * is read-only then (`view`), and follows the draft as it stands: words
	 * typed before it saw that are dropped, never written later over what the
	 * draft became meanwhile. Says whether the draft took the change. */
	const changePrompt = (
		here: { target: QuickTarget; prompt: QuickPromptAgent },
		change: (draft: AgentChatDraft) => AgentChatDraft,
	): boolean => {
		const port = portOf(here.target);
		if (port?.sending || going === here.target.recipient.id || promptMoving(here.prompt)) return false;
		useStore.getState().updateChatDraft(here.prompt.draft, change);
		port?.edited();
		return true;
	};
	/** Adds the box's files to the agent's draft by the box's own ids. */
	const attachPrompt = (here: { target: QuickTarget; prompt: QuickPromptAgent }, added: readonly QuickFileAdded[]) => {
		try {
			const { files, named } = quickPromptFilesToAdd(promptDraft(here.prompt).attachments, added, fileId);
			for (const [file, id] of named) ids.set(file, id);
			changePrompt(here, (draft) => ({ ...draft, attachments: [...draft.attachments, ...files] }));
		} catch (error) {
			// The box checked the same limits against the files it showed.
			console.warn("[quick-message] files the draft can't take", error);
		}
	};
	/** Adds the box's files to the draft by the box's own ids for them. */
	const attach = (place: DraftPlace, added: readonly QuickFileAdded[]) => {
		const draft = draftAt(useComposerDrafts.getState(), place);
		if (draft.sending) return;
		try {
			const { files, named } = quickFilesToAdd(draft.files, added, fileId);
			for (const [file, id] of named) ids.set(file, id);
			useComposerDrafts.getState().change(place, (now) => ({ files: [...now.files, ...files] }));
		} catch (error) {
			// The box checked the same limits against the files it showed.
			console.warn("[quick-message] files the draft can't take", error);
		}
	};

	const heard = (intent: QuickMessageIntent) => {
		if (over) return;
		// A box that says anything but that it closed is shown, even when this
		// window started after it opened, or took it over from another.
		if (intent.kind !== "closed") opens();
		switch (intent.kind) {
			case "write":
			case "send":
			case "attach":
			case "detach":
			case "unquote":
			case "dismiss":
				// Done on a state from before this showing, or on another main
				// window's: it changes no draft and sends nothing. An edit is
				// still answered, and the box takes the draft as it stands.
				// Words to go after whatever a draft holds were typed on no
				// state, and take nothing away.
				if (intent.kind === "write" && intent.after) break;
				if (intent.on.host === host && intent.on.rev > since) break;
				if ("seq" in intent) {
					behind = false;
					edit(intent);
				}
				sync();
				return;
		}
		const { change } = useComposerDrafts.getState();
		switch (intent.kind) {
			case "closed":
				close();
				return;
			case "opened":
				// A showing the box has not named before: what it does on a state
				// from before it changes no draft.
				if (showing?.from !== intent.from || showing.count !== intent.opening) {
					showing = { from: intent.from, count: intent.opening };
					since = rev;
				}
				// A box that opens, or asks again, is told now, changed or not, and
				// by no timer: its person may be typing already, and a window in
				// the background runs its timers late.
				sent = undefined;
				void send();
				return;
			case "choose": {
				// The box shows the words of the one it chose, not its own.
				behind = false;
				edit(intent);
				const target = read(last).find((each) => each.recipient.id === intent.id);
				if (target?.place || target?.prompt) last = intent.id;
				// Its composer starts again for the box, whoever it was.
				stood = undefined;
				wanted = undefined;
				sync();
				return;
			}
			case "write":
			case "send": {
				const prompt = shownPrompt(intent.to);
				const here = prompt ? undefined : shown(intent.to);
				const theirs = prompt?.target ?? here?.target;
				// Typed for one just chosen, without sight of their draft: after
				// what it holds now, whoever wrote that and when.
				const after = intent.kind === "write" && intent.after === true;
				// Typed without words another put in the draft since: none of it is
				// written or sent. The edit is answered, and the box takes the
				// draft as it stands.
				if (theirs && !after && typedBefore(theirs, intent.on.rev)) {
					behind = false;
					edit(intent, true);
					sync();
					return;
				}
				const body = after && theirs ? quickWordsAfter(textOf(theirs) ?? "", intent.body) : intent.body;
				if (prompt) {
					behind = false;
					const written =
						promptDraft(prompt.prompt).text === body || changePrompt(prompt, (draft) => ({ ...draft, text: body }));
					if (written) wrote(prompt.target);
					edit(intent);
					// What goes is what the draft holds: nothing of the box's, where
					// the draft could not take its words. Where the composer has not
					// said yet whether it takes a prompt, the Send waits for it.
					if (intent.kind === "send" && written) {
						const { id } = prompt.target.recipient;
						if (quickPromptSilent(portOf(prompt.target)) && stood !== id) {
							wanted = id;
							wantedIn = showing;
						} else void sendPrompt(prompt.target, showing);
					}
					sync();
					return;
				}
				if (here && !draftAt(useComposerDrafts.getState(), here.place).sending) {
					change(here.place, () => ({ body }));
					wrote(here.target);
				}
				// Words for one the box no longer writes to have nobody to be kept
				// for. A draft on its way stays as it is, and the box follows it.
				behind = !here;
				edit(intent);
				if (here && intent.kind === "send") void sendDraft(here.target, showing);
				sync();
				return;
			}
			case "attach": {
				// Answered either way: the box stops showing what it added once
				// the draft has it, or did not take it.
				edit(intent);
				const prompt = shownPrompt(intent.to);
				if (prompt?.target.recipient.files) attachPrompt(prompt, intent.files);
				const here = shown(intent.to);
				if (here?.target.recipient.files) attach(here.place, intent.files);
				sync();
				return;
			}
			case "detach": {
				const prompt = shownPrompt(intent.to);
				if (prompt) {
					changePrompt(prompt, (draft) => ({
						...draft,
						attachments: draft.attachments.filter((file) => fileId(file) !== intent.id),
					}));
					return;
				}
				const here = idle(intent.to);
				if (here) change(here.place, (draft) => ({ files: draft.files.filter((file) => fileId(file) !== intent.id) }));
				return;
			}
			case "unquote": {
				const here = idle(intent.to);
				if (here) change(here.place, () => ({ answers: undefined }));
				return;
			}
			case "dismiss": {
				const here = shown(intent.to);
				kept.delete(intent.to);
				if (here) change(here.place, () => ({ notice: undefined }));
				sync();
				return;
			}
			case "openInDure": {
				const target = read(last).find((each) => each.recipient.id === intent.id);
				if (!target) return;
				// What its composer says only the agent's pane does is opened
				// there; all else in Work, as is an agent with nowhere for a pane.
				const pane = target.prompt && portOf(target)?.inDurePane ? target.prompt.agentId : undefined;
				void handOver(async () => {
					if (pane !== undefined && (await openPane(pane))) return;
					await openRow({
						key: target.recipient.id,
						...(target.conversation ? { place: target.conversation } : {}),
					});
				}, "could not open the agent in Dure");
				return;
			}
			case "newAgent":
				void handOver(newAgent, "could not open New");
				return;
		}
	};

	const stopHearing = disposableListener(onIntent(heard));
	return () => {
		if (over) return;
		close();
		over = true;
		stopHearing();
	};
}
