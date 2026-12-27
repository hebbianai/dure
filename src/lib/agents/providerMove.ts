import { PROVIDER_IDS, PROVIDERS } from "@/lib/agents/providerCatalog";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import type { Provider } from "@/types";

/** The provider a Chat agent on `provider` can go on with, as the same
 * agent (#2857): another provider whose Chat takes a moved agent. None for
 * an agent in Plan, a mode no such Chat has: only its person may pick a
 * wider one. */
export function providerMoveTarget(
	provider: Provider,
	permissionMode: DureProviderPermissionModeV1,
): Provider | undefined {
	if (!PROVIDERS[provider].structuredChat || permissionMode === "plan")
		return undefined;
	return PROVIDER_IDS.find(
		(id) => id !== provider && PROVIDERS[id].takesMovedChat === true,
	);
}
