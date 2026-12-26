// The main window lists missing managers (#2905) and live children (#4086)
// named by the relation forest. Both use the same background presentation
// and the same timer while a runtime is changing or unreachable. Folder
// answers trigger a fresh read. A login check never retries the order.
import type { NamedChildren } from "@/lib/agents/agentManagerLinkSync";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { listUnlistedAgent, type UnlistedAgentScope } from "@/lib/agents/unlistedAgentListing";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { agentKey, directOfAgent } from "@/lib/work/conversationList";
import { childNeedsSignIn } from "@/lib/work/startSignIn";
import { type FailedStart, readStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";

/** The wait after a manager's first failed listing; it doubles up to the
 * last. */
const FIRST_WAIT_MS = 60_000;
const LAST_WAIT_MS = 16 * FIRST_WAIT_MS;
const LOGIN_WINDOW_MS = 24 * 60 * 60_000;

export interface UnlistedManagerListingDependencies {
	/** The managers the forest names that this client does not list. */
	readManagers(): readonly string[];
	/** Called when the Agent list changes; returns the stop. */
	subscribe(listener: () => void): () => void;
	/** Whether the manager is listed now. */
	list(agentId: string, scope?: UnlistedAgentScope): Promise<boolean>;
	start?: typeof readStart;
	now(): number;
	setTimeout(listener: () => void, delayMs: number): ReturnType<typeof setTimeout>;
	clearTimeout(timer: ReturnType<typeof setTimeout>): void;
}

const defaultDependencies: UnlistedManagerListingDependencies = {
	readManagers: () => agentRelationsOfState(useStore.getState()).unlistedManagers,
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		}),
	list: listUnlistedAgent,
	now: () => Date.now(),
	setTimeout: (listener, delayMs) => setTimeout(listener, delayMs),
	clearTimeout: (timer) => clearTimeout(timer),
};

export function installUnlistedManagerListing(
	deps: UnlistedManagerListingDependencies = defaultDependencies,
	follow?: (tell: NamedChildren) => void,
): () => void {
	let disposed = false;
	const limit = createKeyedConcurrencyLimit(1);
	// A closed runtime stays closed across snapshots, only on that backend.
	const ended = new Set<string>();
	type Child = {
		profile: string;
		lead: string;
		settled: boolean;
		withdrawn?: boolean;
		login?: FailedStart & { unlisted: NonNullable<FailedStart["unlisted"]> };
	};
	const children = new Map<string, Child>();
	const listing = new Set<string>();
	const waits = new Map<string, { attempts: number; dueAt: number }>();
	let timer: ReturnType<typeof setTimeout> | undefined;

	/** Wakes the listing when the first wait ends. */
	const wake = () => {
		if (timer !== undefined) deps.clearTimeout(timer);
		timer = undefined;
		if (disposed || waits.size === 0) return;
		const dueAt = Math.min(...[...waits.values()].map((wait) => wait.dueAt));
		timer = deps.setTimeout(
			() => {
				timer = undefined;
				sync();
			},
			Math.max(0, dueAt - deps.now()),
		);
	};

	const waiting = (key: string) => {
		const { starts, waits } = useFailedStarts.getState();
		return starts.get(key)?.unlisted ?? waits.get(key)?.unlisted;
	};
	const clear = (key: string) => {
		if (waiting(key)) useFailedStarts.getState().keep(key, undefined);
	};

	/** A person's start belongs to Work's listing, which knows the folder
	 * they chose. Check again before presentation, including bare-ID clashes. */
	const listChild = async (agentId: string, child: Child) => {
		const { profile } = child;
		const key = agentKey(profile, agentId);
		const current = () =>
			!disposed && children.get(agentId) === child &&
			!useStore.getState().agents.some((agent) => agent.id === agentId) &&
			startedRowKey(useWorkNewStore.getState()) !== key &&
			!directOfAgent(directConversations().getState().rows, profile, agentId);
		if (!current() || ended.has(key)) return true;
		const { keep } = useFailedStarts.getState();
		if (!child.login && !child.withdrawn) {
			let absent: "ended" | "unmanaged" | undefined;
			const listed = await deps.list(agentId, {
				child: { profile, current, absent: (why) => { absent = why; } },
			});
			if (absent === "ended") ended.add(key);
			if (listed || absent === "ended") {
				if (children.get(agentId) === child) clear(key);
				return true;
			}
			if (!current()) return true;
			if (absent !== "unmanaged") return false;
		}
		if (!child.login) {
			const read = await (deps.start ?? readStart)(profile, agentId);
			if (!current()) return true;
			if (read.is === "starting" || read.is === "other") {
				clear(key);
				return read.is === "other";
			}
			const unlisted = { profile, lead: child.lead, sinceMs: read.updatedAtMs };
			if (read.is === "waits") {
				keep(key, undefined, { agentId, name: read.name, unlisted });
				return true;
			}
			const answered = useFailedStarts.getState().answered.get(key);
			if (!read.start.login || read.start.note ||
				(answered && answered.operationId === read.start.operationId && answered.lastSequence === read.start.lastSequence &&
					sameDureBackendRouteAuthority(answered.authority, read.start.authority))) {
				clear(key);
				return true;
			}
			child.login = { ...read.start, onlyRemove: true, unlisted };
		}
		// While a login waits, check only that login, without rereading the Run.
		const start = child.login;
		const { accounts, sshHosts } = useStore.getState();
		const before = useFailedStarts.getState().starts.get(key);
		const needsLogin = deps.now() - start.unlisted.sinceMs < LOGIN_WINDOW_MS &&
			await childNeedsSignIn(start, accounts, sshHosts);
		if (!current() || before !== useFailedStarts.getState().starts.get(key)) return true;
		if (!needsLogin) {
			clear(key);
			return true;
		}
		if (before !== start) keep(key, start);
		return false;
	};

	const list = async (agentId: string) => {
		listing.add(agentId);
		let listed = false;
		const child = children.get(agentId);
		try {
			listed = await limit(child?.profile ?? "local", async () => {
				if (disposed || children.get(agentId) !== child) return false;
				if (child) return listChild(agentId, child);
				return deps.readManagers().includes(agentId) && deps.list(agentId);
			});
		} catch {
			// Asked again after the wait, like a manager it couldn't list.
		} finally {
			listing.delete(agentId);
		}
		if (disposed) return;
		if (children.get(agentId) !== child) return sync();
		if (child) child.settled = listed;
		if (listed) {
			waits.delete(agentId);
		} else {
			const attempts = child?.login ? 1 : (waits.get(agentId)?.attempts ?? 0) + 1;
			const wait = Math.min(FIRST_WAIT_MS * 2 ** (attempts - 1), LAST_WAIT_MS);
			const due = deps.now() + wait;
			const dueAt = child?.login ? Math.min(due, child.login.unlisted.sinceMs + LOGIN_WINDOW_MS) : due;
			waits.set(agentId, { attempts, dueAt });
		}
		wake();
	};

	const sync = () => {
		if (disposed) return;
		const now = deps.now();
		const named = new Set(deps.readManagers());
		for (const [id, child] of children) if (!child.settled) named.add(id);
		// One listed some other way, or no longer named, waits no more.
		for (const agentId of waits.keys()) {
			if (!named.has(agentId)) waits.delete(agentId);
		}
		for (const agentId of named) {
			const due = waits.get(agentId)?.dueAt ?? now;
			if (!listing.has(agentId) && due <= now) void list(agentId);
		}
		wake();
	};

	const unsubscribe = deps.subscribe(sync);
	const updateChildren: NamedChildren = (named) => {
		for (const [id, child] of children) {
			const next = named.get(id);
			const { profile, lead } = child;
			if (next?.profile === profile && next.lead === lead && !child.withdrawn) continue;
			const key = agentKey(profile, id);
			if (!next && waiting(key) && !useStore.getState().agents.some((agent) => agent.id === id)) {
				// Resync clears the hints before the next snapshot. Keep the row
				// and its confirmation until the Run itself answers.
				if (child.withdrawn) continue;
				children.set(id, { profile, lead, withdrawn: true, settled: false });
			} else {
				children.delete(id);
				if (next?.profile !== profile) clear(key);
			}
			waits.delete(id);
		}
		for (const [id, hint] of named) {
			if (!children.has(id)) children.set(id, { ...hint, settled: ended.has(agentKey(hint.profile, id)) });
		}
		sync();
	};
	const stopQuestions = useFailedStarts.subscribe(({ questions, waits: folders, starts }, before) => {
		if (questions === before.questions && starts === before.starts) return;
		for (const [id, child] of children) {
			const key = agentKey(child.profile, id);
			if (questions !== before.questions && folders.get(key)?.unlisted) {
				children.set(id, { ...child, settled: false });
				waits.delete(id);
			}
			if (before.starts.get(key)?.unlisted && !starts.has(key) && child.login) {
				child.settled = true;
				waits.delete(id);
			}
		}
		if (questions !== before.questions) sync();
	});
	follow?.(updateChildren);
	sync();
	return () => {
		disposed = true;
		stopQuestions();
		for (const [id, child] of children) clear(agentKey(child.profile, id));
		children.clear();
		unsubscribe();
		if (timer !== undefined) deps.clearTimeout(timer);
		timer = undefined;
	};
}
