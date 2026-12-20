// Lists each agent that manages a listed Agent while this client does not
// list it (#2905). The relation forest ignores a fact naming an agent
// outside its list, so the agents it manages stood at the top as if nobody
// managed them. Listed, it is shown by itself, with no pane and no Space,
// and they nest under it in Work, in Spaces and on the phone. The forest
// names these managers (`unlistedManagers`); this computer's backend lists
// each one by its runtime now (unlistedAgentListing.ts). One it can't list
// now (another backend's, one that stopped, one whose runtime is changing)
// is asked again on a later change of the Agent list, after a wait that
// doubles each time, so a manager nobody can list costs a read every
// sixteen minutes at most.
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
}

const defaultDependencies: UnlistedManagerListingDependencies = {
	readManagers: () => agentRelationsOfState(useStore.getState()).unlistedManagers,
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		}),
	list: (agentId) => listUnlistedAgent(agentId),
	now: () => Date.now(),
};

export function installUnlistedManagerListing(
	deps: UnlistedManagerListingDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	const listing = new Set<string>();
	const waits = new Map<string, { attempts: number; dueAt: number }>();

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
			return;
		}
		const attempts = (waits.get(agentId)?.attempts ?? 0) + 1;
		const wait = Math.min(FIRST_WAIT_MS * 2 ** (attempts - 1), LAST_WAIT_MS);
		waits.set(agentId, { attempts, dueAt: deps.now() + wait });
	};

	const sync = () => {
		if (disposed) return;
		const now = deps.now();
		for (const agentId of deps.readManagers()) {
			const due = waits.get(agentId)?.dueAt ?? now;
			if (!listing.has(agentId) && due <= now) void list(agentId);
		}
	};

	const unsubscribe = deps.subscribe(sync);
	sync();
	return () => {
		disposed = true;
		unsubscribe();
	};
}
