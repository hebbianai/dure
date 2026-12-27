import { create } from "zustand";

/** How long Dure looks after the step's button was pressed. */
export const CLOUD_STEP_WAIT_MS = 10 * 60 * 1000;

export interface PublishedEnvironment {
	readonly id: string;
	readonly name: string;
}

interface CloudStepWait {
	readonly sinceMs: number;
	/** What was published when the button was pressed. */
	readonly before?: readonly string[];
	/** Published since, though the agent uses another one. */
	readonly other?: PublishedEnvironment;
	/** Dure sent the message again. */
	readonly sent?: true;
}

/** What this window waits for, by the failed turn's item. */
const useWaits = create<Readonly<Record<string, CloudStepWait>>>(() => ({}));

export const useCloudStepWait = (itemId: string | undefined) =>
	useWaits((waits) => (itemId === undefined ? undefined : waits[itemId]));

export const cloudStepWait = (itemId: string) => useWaits.getState()[itemId];

/** A later press looks for longer, against what the first one found. */
export function beginCloudStepWait(itemId: string): void {
	useWaits.setState((waits) => ({
		[itemId]: { sinceMs: Date.now(), before: waits[itemId]?.before },
	}));
}

/** Changes a wait that still goes on. */
export function updateCloudStepWait(itemId: string, patch: Partial<CloudStepWait>): void {
	useWaits.setState((waits) => (waits[itemId] ? { [itemId]: { ...waits[itemId], ...patch } } : waits));
}

export function endCloudStepWait(itemId: string): void {
	useWaits.setState(({ [itemId]: _, ...others }) => others, true);
}

/** What the published environments say of the step. Only one that is new since
 * `before` does: the cloud refused the task with the others there. */
export function environmentStep(
	environmentId: string | undefined,
	before: readonly string[],
	catalog: readonly PublishedEnvironment[],
): "waiting" | "ready" | PublishedEnvironment {
	const added = catalog.filter(({ id }) => !before.includes(id));
	if (added.length === 0) return "waiting";
	if (environmentId === undefined || added.some(({ id }) => id === environmentId)) return "ready";
	return added[0]!;
}
