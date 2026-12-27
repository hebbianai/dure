import { create } from "zustand";

/** How long Dure looks after the step's button was pressed. */
export const CLOUD_STEP_WAIT_MS = 10 * 60 * 1000;

export interface PublishedEnvironment {
	readonly id: string;
	readonly name: string;
}

interface CloudStepWait {
	readonly sinceMs: number;
	/** What was published when the button was pressed, once Dure could read it. */
	readonly before?: readonly string[];
	/** Published since, though the agent uses another one. */
	readonly other?: PublishedEnvironment;
	/** Dure sent the message again. */
	readonly sent?: true;
	/** Nothing is looked for any more. What was published stays known. */
	readonly ended?: true;
}

/** What this window waits for, by the failed turn's item. */
const useWaits = create<Readonly<Record<string, CloudStepWait>>>(() => ({}));

export const useCloudStepWait = (itemId: string | undefined) =>
	useWaits((waits) => (itemId === undefined ? undefined : waits[itemId]));

/** The wait as it is now, when it still goes on. */
export function openCloudStepWait(itemId: string): CloudStepWait | undefined {
	const wait = useWaits.getState()[itemId];
	return wait && goesOn(wait) && Date.now() - wait.sinceMs < CLOUD_STEP_WAIT_MS ? wait : undefined;
}

export const goesOn = ({ sent, ended, other }: CloudStepWait) => !sent && !ended && !other;

/** A later press looks for longer, against what the first one found and what
 * the person was told of since. */
export function beginCloudStepWait(itemId: string): void {
	useWaits.setState((waits) => {
		const { before, other } = waits[itemId] ?? {};
		return {
			[itemId]: { sinceMs: Date.now(), before: other ? [...(before ?? []), other.id] : before },
		};
	});
}

/** Changes a wait that still goes on. */
export function updateCloudStepWait(itemId: string, patch: Partial<CloudStepWait>): void {
	useWaits.setState((waits) => (waits[itemId] ? { [itemId]: { ...waits[itemId], ...patch } } : waits));
}

export const endCloudStepWait = (itemId: string) => updateCloudStepWait(itemId, { ended: true });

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
