// The send of the box that writes to an agent first (#3111): what Work's
// box does when the person presses Send, and what the quick message box
// (#3098) asks the main window to do for them. One function, so one draft and
// one Send lock: the draft's `sending`, under the draft's own place.
import { type DraftPlace, draftAt, useComposerDrafts, writeFirstPlace } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { writeFirst } from "@/lib/work/writeFirst";
import {
	currentWorkTerminal,
	type ResumeAction,
	type TerminalAgent,
	type TerminalWrite,
	writeWorkTerminal,
} from "@/lib/work/writeWorkTerminal";
import { noticeText } from "@/lib/team/teamNotices";
import type { ComposerSent } from "@/lib/team/composerSend";

export { writeFirstPlace };

/** A post the person's device keeps and sends again: it goes from the box,
 * as one sent does, and its conversation shows once it is in. */
export const NOT_SENT = "not_sent";

// Send still locks on the draft. A concurrent recovery action needs the
// answer from that Send, including a typed failure of the launch.
const terminalWrites = new Map<DraftPlace, Promise<TerminalWrite>>();

function requireStarted({ resumed, outcome, cause }: TerminalWrite) {
	if (resumed || outcome?.taken) return;
	if (cause !== undefined) throw cause;
	throw new Error(noticeText(outcome?.notice ?? { reason: "terminal.changed" }, undefined));
}

/** Send takes the draft once. An explicit Resume can also run without a
 * message, or join a Send already reopening the same terminal. */
export async function sendWriteFirstDraft(
	place: DraftPlace,
	to: { profile: string; agentId: string; resume?: ResumeAction & { agent: TerminalAgent } },
	list: Pick<DirectConversations, "openWith" | "workspaceOf"> = directConversations(),
): Promise<(ComposerSent & { resumed?: true }) | undefined> {
	const { change } = useComposerDrafts.getState();
	const { body, files, sending, notice } = draftAt(useComposerDrafts.getState(), place);
	if (sending) {
		if (to.resume) requireStarted((await terminalWrites.get(place)) ?? {});
		return undefined;
	}
	// Only explicit Send may repeat a possibly delivered message or accept a
	// changed target. Resume still opens the terminal for inspection.
	const inspect = to.resume && (notice?.reason === "terminal.unconfirmed" || notice?.reason === "terminal.changed");
	const deliver = !inspect && (!!body.trim() || files.length > 0);
	if (!deliver && !to.resume) return undefined;
	const terminal = to.resume?.agent ?? currentWorkTerminal(to);
	const lock = () => change(place, () => ({ sending: true, ...(deliver ? { notice: undefined } : {}) }));
	let result: TerminalWrite;
	try {
		if (terminal) {
			// Publish the promise before notifying synchronous subscribers of
			// the lock. Start the actual write only once the draft is locked.
			let start!: (operation: Promise<TerminalWrite>) => void;
			const writing = new Promise<TerminalWrite>((resolve) => { start = resolve; });
			terminalWrites.set(place, writing);
			lock();
			start(writeWorkTerminal(terminal, deliver ? body : "", deliver ? files : [], to.resume));
			result = await writing;
		} else {
			lock();
			result = { outcome: await writeFirst(list, to, body, crypto.randomUUID(), files) };
		}
	} catch (cause) {
		change(place, () => ({ sending: false }));
		throw cause;
	} finally {
		terminalWrites.delete(place);
	}
	const { outcome, resumed } = result;
	const kept = outcome?.taken === false && outcome.notice.reason === NOT_SENT;
	change(place, (now) => ({
		sending: false,
		...(deliver && outcome ? { notice: outcome.taken ? undefined : outcome.notice } : {}),
		...(outcome?.taken || kept ? {
			body: now.body === body ? "" : now.body,
			files: now.files.filter((file) => !files.includes(file)),
		} : {}),
	}));
	if (to.resume) requireStarted(result);
	return { taken: outcome?.taken ?? false, kept, ...(resumed ? { resumed } : {}) };
}
