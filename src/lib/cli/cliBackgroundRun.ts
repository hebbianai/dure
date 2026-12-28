import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { sameDureBackendRouteTarget } from "@/lib/ipc/dureBackendRoute";
import { presentManagedRunProjectionInBackground } from "@/lib/cli/managedRunBackgroundPresentation";
import {
	type ManagedRunSpawnProjectionInput,
	parseManagedRunProjectionInput,
} from "@/lib/cli/managedRunPresentationModel";
import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { readRunLaunch } from "@/lib/ipc/dureRunLaunch";
import { useStore } from "@/store";

/** The native broker can retire a request before the main window receives
 * its event. Use it only to locate a Run. The backend supplies both the
 * launch and the current binding, and presentation still checks the Host. */
async function recoverRegistration(hint: ManagedRunSpawnProjectionInput) {
	const { agentId, operationId, backendProfileId } = hint;
	const listed = () =>
		useStore.getState().agents.some((agent) => agent.id === agentId);
	if (!backendProfileId || listed()) return;
	const authority = await resolveSelectedDureBackendRouteAuthority(backendProfileId);
	if (!sameDureBackendRouteTarget(hint, authority.target)) return;
	const client = createDureAgentRuntimeClient({ profileId: backendProfileId });
	const current = await client.inspectExact(agentId, authority);
	if (
		current.state !== "stable" ||
		current.interactionProfile !== "native_cli" ||
		current.sessionId !== hint.sessionId ||
		current.workspaceId !== hint.workspaceId ||
		!sameHmuxManagedGeneration(current.stopFence, hint.generation)
	)
		return;
	const read = await readRunLaunch(authority, agentId, operationId);
	if (read.interactionProfile !== "native_cli") return;
	const { interactionProfile: _native, hasClientParent: _remoteParent, parent, ...launch } = read;
	const { project } = current.projectionContext;
	if (
		(current.launchIdempotencyKey !== null &&
			current.launchIdempotencyKey !== launch.launchIdempotencyKey) ||
		launch.projectId !== project.projectId ||
		launch.providerId !== current.providerId ||
		launch.sessionId !== current.sessionId ||
		launch.workspaceId !== current.workspaceId ||
		!sameHmuxManagedGeneration(launch.generation, current.stopFence) ||
		listed()
	)
		return;
	// A remote server's receipt cannot assert a parent on this computer;
	// agentManagerLinkSync applies authoritative remote-to-local links via
	// serverAgentManagerLink.
	const recoveredParent =
		authority.target.source === "local" && parent !== undefined ? { parent } : {};
	return parseManagedRunProjectionInput({
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		...authority.target,
		backendProfileId,
		...launch,
		...recoveredParent,
		projectPath: project.rootPath,
		executionProfile: current.executionProfile,
		providerConversationRef: current.providerConversationRef,
		permissionMode: current.launchSelection.permissionMode,
	});
}

interface BackgroundRunDependencies {
	claim(reqId: string): Promise<boolean>;
	complete(reqId: string, result: unknown, action: string): Promise<unknown>;
	isMainWindow(): boolean;
	flush(): Promise<void>;
}

export async function dispatchCliBackgroundRun(
	{
		reqId,
		action,
		params,
	}: { reqId: string; action: string; params: Record<string, unknown> },
	dependencies: BackgroundRunDependencies,
): Promise<boolean> {
	if (action !== "agent.run-background") return false;
	if (!dependencies.isMainWindow()) return true;
	const claimed = await dependencies.claim(reqId);
	let result: unknown;
	try {
		const input = parseManagedRunProjectionInput(params);
		const projection = claimed ? input : await recoverRegistration(input);
		if (!projection) return true;
		const agent = await presentManagedRunProjectionInBackground(projection);
		await dependencies.flush();
		result = {
			ok: true,
			agent: { agentId: agent.id, sessionId: agent.sessionId },
		};
	} catch (error) {
		if (!claimed) console.warn("[background Run recovery]", error);
		const code =
			error &&
			typeof error === "object" &&
			"code" in error &&
			typeof error.code === "string"
				? error.code
				: "run_background_registration_failed";
		result = {
			ok: false,
			error: {
				code,
				message: error instanceof Error ? error.message : String(error),
			},
		};
	}
	if (claimed) await dependencies.complete(reqId, result, action);
	return true;
}
