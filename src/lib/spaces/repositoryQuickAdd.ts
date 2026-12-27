import type { Provider } from "@/types";

/** How many agent buttons the head row carries inline before the '+' menu.
 *  Three is what fits beside a readable repository name at a comfortable
 *  sidebar width; the rest of the providers stay one hover away in the menu. */
export const INLINE_QUICK_ADD_PROVIDER_LIMIT = 3;

export interface RepositoryQuickAddTarget {
	/** Repository name — the head row's own label. */
	readonly label: string;
	/** Working folder for the new terminal or agent. */
	readonly path: string;
	/** Registered project, when the repository has one. */
	readonly projectId?: string;
	/** SSH host id for a remote repository; absent means local. */
	readonly hostId?: string;
}

export function quickAddAgentName(
	provider: Provider,
	projectAgentNames: readonly string[],
): string {
	let index = projectAgentNames.length + 1;
	while (projectAgentNames.includes(`${provider}-${index}`)) index += 1;
	return `${provider}-${index}`;
}
