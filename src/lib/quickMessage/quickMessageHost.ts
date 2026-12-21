// The main window's half of the quick message box (#3098). The box is a small
// floating window that reaches no backend; this window holds the one draft
// and the one Send, Work's own (useComposerDrafts, sendComposerDraft,
// sendWriteFirstDraft), and tells the box what to show. The window that shows
// the app's alerts keeps it, beside the menu bar item
// (alertingWindowServices.ts).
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
import type { QuickFileAdded, QuickMessageIntent, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";
import { openNewAgent, readQuickTargets } from "@/lib/quickMessage/quickMessageWork";
import { disposableListener } from "@/lib/platform/disposableListener";
import { type DraftPlace, draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { sendComposerDraft } from "@/lib/team/composerSend";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { messageQuote } from "@/lib/team/messageQuote";
import { nameInWords } from "@/lib/team/principalLine";
import { conversationKey, type TeamDraftFile, type TeamNotice, type TeamOutcome } from "@/lib/team/teamModel";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { sendWriteFirstDraft } from "@/lib/work/sendWriteFirst";
import { followWorkListedRows } from "@/lib/work/workListedRows";

/** What a post the device keeps says in the box, which lists no kept posts:
 * its words went from the box and go again once the host answers. */
const KEPT: TeamNotice = { reason: "not_sent" };
const UNREACHED = async (): Promise<TeamOutcome> => ({ taken: false, notice: { reason: "unavailable" } });

interface QuickMessageHostDeps {
	/** Whether a native side is there to show the box. */
	available?: () => boolean;
	publish?: (state: QuickMessageState) => Promise<void>;
	onIntent?: (heard: (intent: QuickMessageIntent) => void) => Promise<() => void>;
	/** Hides the box. */
	hide?: () => Promise<void>;
	/** Work's rows as the box's recipients, as the app holds them now. */
	read?: () => readonly QuickTarget[];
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
	follow = followWorkListedRows,
	conversations: openConversations = openQuickConversations,
	clientOf = (profile) => directConversations().workspaceOf(profile)?.client,
	sendFirst = sendWriteFirstDraft,
	openRow = openWorkRow,
	newAgent = openNewAgent,
	defer = (run) => setTimeout(run, 0),
	host = crypto.randomUUID(),
}: QuickMessageHostDeps = {}): () => void {
	if (!available()) return () => undefined;
	let over = false;
	let open = false;
	/** The recipient last picked or sent to: in memory, for this run. */
	let last: string | undefined;
	let applied = { from: "", seq: 0 };
	let rev = 0;
	let sent: string | undefined;
	let pending = false;
	/** A state is on its way to the box; `again` sends one more after it. */
	let publishing = false;
	let again = false;
	let following: (() => void) | undefined;
	/** The workspace written into while one of its conversations is chosen. */
	let held: { profile: string; conversations: QuickConversations; read?: string; stop: () => void } | undefined;
	/** What the box says of a post the device keeps, by recipient. */
	const kept = new Map<string, TeamNotice>();
	const ids = new WeakMap<TeamDraftFile, string>();
	let files = 0;
	const fileId = (file: TeamDraftFile) => {
		let id = ids.get(file);
		if (id === undefined) {
			files += 1;
			id = `file-${files}`;
			ids.set(file, id);
		}
		return id;
	};

	const current = () => {
		const targets = read();
		const target = chosenTarget(targets, last);
		// One gone, or only Work writes to now, is not chosen when it comes
		// back: the person picks again.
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

	const view = (target: QuickTarget) => {
		if (!target.place) return null;
		const draft = draftAt(useComposerDrafts.getState(), target.place);
		const there = held?.profile === target.profile ? held.conversations : undefined;
		const key = target.conversation && conversationKey(target.conversation.organization, target.conversation.conversation);
		const quote =
			draft.answers && key
				? quickQuote(messageQuote(there?.messages(key), draft.answers.seq), (author) => {
						const principal = there?.author(author);
						// Between two, an agent who wrote is the one chosen.
						return principal?.kind === "agent" ? target.recipient.name : nameInWords(principal?.name);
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
		const state: QuickMessageState = {
			host,
			rev: 0,
			recipients: targets.map((each) => each.recipient),
			chosen: target?.recipient.id ?? null,
			draft: target ? view(target) : null,
			applied,
		};
		const signature = JSON.stringify(state);
		if (signature === sent) return;
		sent = signature;
		rev += 1;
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
		const stops = [follow(sync), useComposerDrafts.subscribe(sync)];
		following = () => {
			for (const stop of stops) stop();
		};
	};
	const close = () => {
		open = false;
		following?.();
		following = undefined;
		release();
	};
	const hideBox = async () => {
		close();
		try {
			await hide();
		} catch (error) {
			console.warn("[quick-message] could not hide the box", error);
		}
	};
	/** Dure comes forward first and the box hides after: a box hidden while
	 * it has the focus gives the front back to the app it came over. */
	const handOver = async (forward: () => Promise<void>, failed: string) => {
		try {
			await forward();
		} catch (error) {
			console.warn(`[quick-message] ${failed}`, error);
		}
		await hideBox();
	};

	/** Sends the chosen recipient's draft as Work's box does. */
	const sendDraft = async (target: QuickTarget) => {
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
			// One picked while it went is the newer choice: it stays, and so
			// does the box, with what is being written to them.
			if (open && last === recipient.id) await hideBox();
			else sync();
			return;
		}
		// Work lists a post it keeps above its box; the box lists none.
		if (outcome.kept && conversation) kept.set(recipient.id, KEPT);
		sync();
	};

	const edit = (intent: { from: string; seq: number }) => {
		applied = { from: intent.from, seq: intent.seq };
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
		const { change } = useComposerDrafts.getState();
		switch (intent.kind) {
			case "closed":
				close();
				return;
			case "opened":
				opens();
				// A box that opens again is told at once, changed or not.
				sent = undefined;
				sync();
				return;
			case "choose": {
				edit(intent);
				const target = read().find((each) => each.recipient.id === intent.id);
				if (target?.place) last = intent.id;
				sync();
				return;
			}
			case "write":
			case "send": {
				edit(intent);
				const here = shown(intent.to);
				if (here && !draftAt(useComposerDrafts.getState(), here.place).sending) {
					change(here.place, () => ({ body: intent.body }));
				}
				if (here && intent.kind === "send") void sendDraft(here.target);
				sync();
				return;
			}
			case "attach": {
				// Answered either way: the box stops showing what it added once
				// the draft has it, or did not take it.
				edit(intent);
				const here = shown(intent.to);
				if (here?.target.recipient.files) attach(here.place, intent.files);
				sync();
				return;
			}
			case "detach": {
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
				const target = read().find((each) => each.recipient.id === intent.id);
				if (!target) return;
				void handOver(
					() =>
						openRow({
							key: target.recipient.id,
							...(target.conversation ? { place: target.conversation } : {}),
							...(target.agentId === undefined ? {} : { agentId: target.agentId }),
						}),
					"could not open the agent in Work",
				);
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
