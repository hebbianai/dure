import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import type { Provider } from "@/types";

/** Opens New with a project and a published cloud environment picked; what the
 * person already wrote there stays. */
export function openNewCloudAgent({
	provider,
	accountId,
	projectId,
	environmentId,
}: {
	provider: Provider;
	accountId: string;
	projectId: string;
	environmentId: string;
}): void {
	const picked = {
		provider,
		accountId,
		projectId,
		folderPath: undefined,
		hostId: null,
		cloud: { kind: "cloud" as const, environmentId },
	};
	const { show, change } = useWorkNewStore.getState();
	show({ ...picked, model: null, effort: null, permission: "inherit", name: null, reportsTo: null });
	change(picked);
	useWindowSidebarStore.getState().setTab("work");
}
