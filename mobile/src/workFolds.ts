/**
 * The groups of the Work list the person folded (#3089), kept on this phone
 * alone: a folded group stays folded when the app opens again. A group is
 * named by its key in the list (`WorkItemGroup.key`).
 */

const KEY = "dure.work.foldedGroups";

export function loadWorkFolds(storage: Pick<Storage, "getItem"> = localStorage): ReadonlySet<string> {
	try {
		const kept: unknown = JSON.parse(storage.getItem(KEY) ?? "[]");
		return new Set(Array.isArray(kept) ? kept.filter((key): key is string => typeof key === "string") : []);
	} catch {
		return new Set();
	}
}

/** Folds the group `key`, or opens it again. */
export function saveWorkFold(
	key: string,
	folded: boolean,
	storage: Pick<Storage, "getItem" | "setItem" | "removeItem"> = localStorage,
): void {
	const keys = new Set(loadWorkFolds(storage));
	if (folded) keys.add(key);
	else keys.delete(key);
	try {
		if (keys.size) storage.setItem(KEY, JSON.stringify([...keys]));
		else storage.removeItem(KEY);
	} catch {
		// Storage that refuses keeps the fold for this screen only.
	}
}
