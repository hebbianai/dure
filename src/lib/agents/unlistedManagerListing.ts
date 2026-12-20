// Lists each agent that manages a listed Agent while this client does not
// list it (#2905). The relation forest ignores a fact naming an agent
// outside its list, so the agents it manages stood at the top as if nobody
// managed them. Listed, it is shown by itself, with no pane and no Space,
// and they nest under it in Work, in Spaces and on the phone. The forest
// names these managers (`unlistedManagers`); this computer's backend lists
// each one as `dure run` presents it (unlistedAgentListing.ts). One it can't
// list now (another backend's, one that stopped, one whose runtime is
// changing) is asked again after a wait that doubles each time, so a
// manager nobody can list costs a read every sixteen minutes at most. The
// one timer runs only while a named manager waits.
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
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
	list(agentId: string): Promise<boolean>;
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
	list: (agentId) => listUnlistedAgent(agentId),
	now: () => Date.now(),
	setTimeout: (listener, delayMs) => setTimeout(listener, delayMs),
	clearTimeout: (timer) => clearTimeout(timer),
};

export function installUnlistedManagerListing(
	deps: UnlistedManagerListingDependencies = defaultDependencies,
): () => void {
	let disposed = false;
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

	const list = async (agentId: string) => {
		listing.add(agentId);
		let listed = false;
		try {
			listed = await deps.list(agentId);
		} catch {
			// Asked again after the wait, like a manager it couldn't list.
		} finally {
			listing.delete(agentId);
		}
		if (disposed) return;
		if (listed) {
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
	sync();
	return () => {
		disposed = true;
		unsubscribe();
		if (timer !== undefined) deps.clearTimeout(timer);
		timer = undefined;
	};
}
