import { keptByPlace } from "@/lib/agents/agentHostReferences";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { pathKey } from "@/lib/files/paths";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { agentKey } from "@/lib/work/conversationList";
import { readStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";

interface Attempt {
	conversation: string;
	seq: number;
	gone: boolean;
	busy: boolean;
	retry: boolean;
	/** Its start was under way when last read, or is being read. */
	underWay: boolean;
	/** Reads that failed in a row. */
	missed: number;
}

/** How soon a start that may still be at it, or one that couldn't be read, is
 * read again. It ends with the start, or once the start counts as cut off. */
const READ_AGAIN_MS = 30_000;
/** After this many failed reads in a row, only a new message, selection or
 * reconnection reads again. */
const MOST_MISSED = 5;

/**
 * New and the existing direct conversation feed can arrive in either order.
 * Only the main window fills in the missing app agents. No new watch, pane,
 * message or launch is needed. An agent that has none to list may have failed
 * to start, which its row then says (#3532).
 */
export function installWorkAgentListing(
	direct: Pick<DirectConversations, "getState" | "subscribe"> = directConversations(),
	list = listUnlistedAgent,
	start = readStart,
): () => void {
	// A new conversation need not wait behind a page of older ones.
	const limit = createKeyedConcurrencyLimit(1);
	const attempts = new Map<string, Attempt>();
	let pending = useWorkNewStore.getState().started;
	let stopped = false;
	/** Agents of New whose folder is settled. */
	const placed = new Set<string>();
	const timers = new Set<ReturnType<typeof setTimeout>>();

	const sync = (picked?: string) => {
		const { rows, sources } = direct.getState();
		const ready = new Set(sources.filter((item) => item.state === "ready").map((item) => item.profile));
		// Presentation cannot insert a second owner of the same bare id.
		// In particular, never overwrite an agent on a different backend.
		const { agents } = useStore.getState();
		const listed = new Set(agents.map((agent) => agent.id));
		const wanted = new Set<string>();
		// Rows of a backend that is away. What was read of them stands.
		const away = new Set<string>();
		// `gone`: this backend runs it no more. Only a start that the person ended
		// at its folder's question still says why (#3460).
		const consider = (profile: string, agentId: string, conversation: string, seq: number, gone = false) => {
			const key = agentKey(profile, agentId);
			const startedByNew = () => {
				const latest = useWorkNewStore.getState().started;
				return latest?.profile === profile && latest.agentId === agentId &&
					latest.conversation === conversation ? latest : undefined;
			};
			// The feed may list New's agent first, by its place alone. New's
			// answer then says whether the person chose that folder.
			const placeAgain = listed.has(agentId);
			if (placeAgain && (placed.has(key) || !startedByNew()?.place ||
				!agents.some((agent) => agent.id === agentId && keptByPlace(agent)))) return;
			if (wanted.has(key)) return;
			wanted.add(key);
			const previous = attempts.get(key);
			if (previous?.conversation === conversation) {
				if (previous.seq === seq && previous.gone === gone && picked !== key) return;
				if (previous.busy) {
					previous.retry = true;
					return;
				}
			}

			const attempt: Attempt = { conversation, seq, gone, busy: true, retry: false, underWay: false, missed: previous?.missed ?? 0 };
			attempts.set(key, attempt);
			const current = () => !stopped && attempts.get(key) === attempt &&
				!useStore.getState().agents.some((agent) => agent.id === agentId && !(placeAgain && keptByPlace(agent)));
			const startedHere = (path: string) => {
				const place = startedByNew()?.place;
				return typeof place === "string" && pathKey(place) === pathKey(path);
			};
			const readLater = () => {
				const timer = setTimeout(() => {
					timers.delete(timer);
					if (current()) sync(key);
				}, READ_AGAIN_MS);
				timers.add(timer);
			};
			const priority = picked === key || useWorkConversationStore.getState().selected === key;
			void limit(priority ? `selected\n${profile}` : profile, async () => {
				if (!current()) return;
				attempt.underWay = true;
				try {
					const { keep } = useFailedStarts.getState();
					const answered = startedByNew() !== undefined;
					if (await list(agentId, { work: { profile, current, startedHere } })) {
						attempt.underWay = false;
						if (answered) placed.add(key);
						return keep(key, undefined);
					}
					if (placeAgain || !current()) return;
					const read = await start(profile, agentId);
					if (!current()) return;
					const failed = read.is === "failed" && (!gone || read.start.folderDeclined) ? read.start : undefined;
					keep(key, failed, read.is === "waits" ? { agentId, name: read.name } : undefined);
					attempt.missed = 0;
					attempt.underWay = read.is === "starting" || read.is === "waits";
					if (attempt.underWay) readLater();
				} catch {
					attempt.missed += 1;
					if (!current()) return;
					if (attempt.missed < MOST_MISSED) readLater();
					// Its backend ended it, whatever was read of it before.
					else if (gone && !useFailedStarts.getState().starts.get(key)?.folderDeclined) useFailedStarts.getState().keep(key, undefined);
				} finally {
					attempt.busy = false;
					if (attempt.retry && !stopped && attempts.get(key) === attempt) sync(key);
				}
			});
		};

		const known = useFailedStarts.getState();
		const { selected } = useWorkConversationStore.getState();
		for (const row of rows) {
			const { profile } = row.source;
			if (pending?.profile === profile && pending.conversation === row.conversation) pending = null;
			if (row.kind !== "dm") continue;
			const [party, other] = row.with.filter((member) => member.kind === "agent");
			if (other || !party?.agentId) continue;
			const gone = party.here === false;
			const key = agentKey(profile, party.agentId);
			// The rows of removed agents add up, so one is read only where it shows.
			if (gone && selected !== key && !known.waits.has(key) && !known.starts.get(key)?.folderDeclined) continue;
			if (!ready.has(profile)) {
				if (!listed.has(party.agentId)) away.add(key);
				continue;
			}
			consider(profile, party.agentId, row.conversation, row.newest.seq, gone);
		}
		if (pending) consider(pending.profile, pending.agentId, pending.conversation, pending.seq);
		for (const key of attempts.keys()) if (!wanted.has(key)) attempts.delete(key);
		// Listed since, by any way, or its conversation is gone.
		const { starts, waits, keep } = useFailedStarts.getState();
		for (const [key, start] of [...starts, ...waits]) {
			if (start.unlisted && !listed.has(start.agentId)) continue;
			if (!wanted.has(key) && !away.has(key)) keep(key, undefined);
		}
	};

	const stops = [
		direct.subscribe(() => sync()),
		useWorkNewStore.subscribe(({ started }, before) => {
			if (started !== before.started) {
				pending = started;
				sync(started ? agentKey(started.profile, started.agentId) : undefined);
			}
		}),
		useWorkConversationStore.subscribe(({ selected }, before) => {
			if (selected && selected !== before.selected) sync(selected);
		}),
		useFailedStarts.subscribe(({ again, questions }, before) => {
			if (again && again !== before.again) sync(again.key);
			if (questions !== before.questions)
				for (const [key, { underWay }] of [...attempts]) if (underWay) sync(key);
		}),
	];
	sync();
	return () => {
		stopped = true;
		for (const stop of stops) stop();
		for (const timer of timers) clearTimeout(timer);
	};
}
