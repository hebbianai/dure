export function validSpawnParent(
	value: unknown,
): value is { readonly sessionId: string; readonly workspaceId: string };
export function validSpawnParentAgent(
	value: unknown,
): value is { readonly agentId: string };
export function validSpawnParentClient(
	value: unknown,
): value is { readonly clientId: string; readonly agentId: string };
