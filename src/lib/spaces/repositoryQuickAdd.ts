import type { Provider } from "@/types";

export interface RepositoryQuickAddTarget {
	/** Working folder for the new terminal or agent. */
	readonly path: string;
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
