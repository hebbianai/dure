import {
	countsTowardNeedsPersonRollup,
	countProgramStatusRows,
} from "./spacesStateFilter";
import { matchesSpacesQuery, openSpaceRowSearchParts } from "./spacesSearch";
import type { NeedsPersonReason } from "@/lib/agents/needsPerson";

/** Popout desktops sit right after their origin (사용자 요청); a popout whose
 *  origin is gone trails the list so its panes keep a surface. The origin is
 *  `originSpaceId` — the field the store writes and rehydrates; the
 *  compatibility view's `originDesktopId` is stripped on every write. */
export function orderDesktopsWithPopouts<
	D extends {
		readonly id: string;
		readonly kind?: "popout";
		readonly originSpaceId?: string;
	},
>(desktops: readonly D[]): readonly D[] {
	const regular = desktops.filter((desktop) => desktop.kind !== "popout");
	const popouts = desktops.filter((desktop) => desktop.kind === "popout");
	const attached = new Set<string>();
	const ordered = regular.flatMap((desktop) => [
		desktop,
		...popouts.filter((popout) => {
			const match = popout.originSpaceId === desktop.id;
			if (match) attached.add(popout.id);
			return match;
		}),
	]);
	return [...ordered, ...popouts.filter((popout) => !attached.has(popout.id))];
}

/** Count the entire Space, even during search. Only the pin partitions change
 * layout order. A wait never changes a pane's position under the pointer. */
export function groupSpacePanes<
	D extends {
		id: string;
		name: string;
		kind?: "popout";
		originSpaceId?: string;
	},
	R extends Parameters<typeof openSpaceRowSearchParts>[0] & {
		desktopId: string;
		key: string;
		pinned?: boolean;
		focused?: boolean;
		needsPerson?: NeedsPersonReason;
		programStatusKind?: string;
	},
>(
	desktops: readonly D[],
	rows: readonly R[],
	query: string,
	collapsed: Readonly<Record<string, true>>,
) {
	const buckets = new Map<string, R[]>();
	for (const row of rows) {
		const bucket = buckets.get(row.desktopId);
		if (bucket) bucket.push(row);
		else buckets.set(row.desktopId, [row]);
	}
	const sshFolders = new Map<string, { hostId: string; path: string }>();
	const selectionOrder: string[] = [];
	const groups = orderDesktopsWithPopouts(desktops).flatMap((desktop) => {
		const all = buckets.get(desktop.id) ?? [];
		// A Space has no host of its own. Use its focused pane, or a
		// single unambiguous folder in a saved layout, before filtering.
		const focused = all.find((row) => row.focused);
		const folder = focused ?? all[0];
		if (
			folder?.hostId &&
			folder.cwd &&
			(focused ||
				all.every(
					(row) => row.hostId === folder.hostId && row.cwd === folder.cwd,
				))
		) {
			sshFolders.set(desktop.id, { hostId: folder.hostId, path: folder.cwd });
		}
		const matches = matchesSpacesQuery(query, [desktop.name]);
		const visible = matches
			? all
			: all.filter((row) =>
					matchesSpacesQuery(query, openSpaceRowSearchParts(row)),
				);
		if (!matches && !visible.length) return [];
		const spaces = [
			...visible.filter((row) => row.pinned),
			...visible.filter((row) => !row.pinned),
		];
		if (!collapsed[desktop.id])
			selectionOrder.push(...spaces.map((row) => row.key));
		return [
			{
				desktop,
				spaces,
				attentionCount: all.filter(countsTowardNeedsPersonRollup).length,
				programStatusCount: countProgramStatusRows(all),
			},
		];
	});
	return { groups, selectionOrder, sshFolders };
}
