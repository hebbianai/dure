// The main window lists missing managers (#2905) and live children (#4086)
// named by the relation forest. Both use the same background presentation
// and the same timer while a runtime is changing or unreachable. A child
// that stopped, or needs the person before it can start, waits for another
// manager announcement instead of another read.
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { listUnlistedAgent, type UnlistedAgentScope } from "@/lib/agents/unlistedAgentListing";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { agentKey, directOfAgent } from "@/lib/work/conversationList";
import { readStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";

/** The wait after a manager's first failed listing; it doubles up to the
 * last. */
const FIRST_WAIT_MS = 60_000;
const LAST_WAIT_MS = 16 * FIRST_WAIT_MS;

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
	follow?: (tell: (children: ReadonlyMap<string, string>) => void) => void,
): () => void {
	let disposed = false;
	type Child = { profile: string; settled: boolean };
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
		if (!current()) return true;
		let absent: "ended" | "unmanaged" | undefined;
		const listed = await deps.list(agentId, {
			child: { profile, current, absent: (why) => { absent = why; } },
		});
		if (listed || !current() || absent === "ended") return true;
		if (absent !== "unmanaged") return false;
		const read = await (deps.start ?? readStart)(profile, agentId);
		if (!current()) return true;
		const unlisted = { profile, sinceMs: deps.now() };
		const { keep } = useFailedStarts.getState();
		if (read.is === "failed" && read.start.login && !read.start.note) {
			keep(key, { ...read.start, onlyRemove: true, unlisted });
		} else if (read.is === "waits") {
			keep(key, undefined, { agentId, name: read.name, unlisted });
		}
		return read.is !== "starting";
	};

	const list = async (agentId: string) => {
		listing.add(agentId);
		let listed = false;
		const child = children.get(agentId);
		try {
			if (child) child.settled = await listChild(agentId, child);
			else listed = await deps.list(agentId);
		} catch {
			// Asked again after the wait, like a manager it couldn't list.
		} finally {
			listing.delete(agentId);
		}
		if (disposed) return;
		if (child && children.get(agentId) !== child) return sync();
		if (listed || child?.settled) {
			waits.delete(agentId);
		} else {
			const attempts = (waits.get(agentId)?.attempts ?? 0) + 1;
			const wait = Math.min(FIRST_WAIT_MS * 2 ** (attempts - 1), LAST_WAIT_MS);
			waits.set(agentId, { attempts, dueAt: deps.now() + wait });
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
	const updateChildren = (named: ReadonlyMap<string, string>) => {
		for (const [id, { profile }] of children) {
			if (named.get(id) === profile) continue;
			children.delete(id);
			const key = agentKey(profile, id);
			const { starts, waits, keep } = useFailedStarts.getState();
			if (starts.get(key)?.unlisted || waits.get(key)?.unlisted) keep(key, undefined);
		}
		for (const [id, profile] of named) if (!children.has(id)) children.set(id, { profile, settled: false });
		sync();
	};
	follow?.(updateChildren);
	sync();
	return () => {
		disposed = true;
		updateChildren(new Map());
		unsubscribe();
		if (timer !== undefined) deps.clearTimeout(timer);
		timer = undefined;
	};
}
