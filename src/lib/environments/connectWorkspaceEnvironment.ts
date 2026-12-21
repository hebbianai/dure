import { errorMessage } from "@/lib/payloadGuards";
import { createSshHostDurably } from "@/lib/ssh/sshCredentialLifecycle";
import { useStore } from "@/store";
import type { Project } from "@/types";
import type { WorkspaceEnvironment } from "./workspaceEnvironmentContract";

/** Carries the Host registered for a workspace environment when opening its
 *  project over SSH fails (for example on an unknown host key). */
export class WorkspaceEnvironmentConnectError extends Error {
	constructor(
		readonly hostId: string,
		readonly cause: unknown,
	) {
		super(errorMessage(cause));
		this.name = "WorkspaceEnvironmentConnectError";
	}
}

/** Reuse canonical SSH registration and project inspection, including host-key trust. */
export async function connectWorkspaceEnvironment(
	environment: WorkspaceEnvironment,
): Promise<Project> {
	if (environment.status !== "running" || !environment.connection)
		throw new Error("environment_not_running");
	const connection = environment.connection;
	const { host } = await createSshHostDurably({
		name: environment.name,
		host: connection.host,
		port: connection.port,
		user: connection.user,
		auth: connection.keyPath ? "key" : "auto",
		...(connection.keyPath ? { keyPath: connection.keyPath } : {}),
	});
	try {
		return await useStore
			.getState()
			.ensureProjectForPath(connection.projectRoot, host.id);
	} catch (cause) {
		throw new WorkspaceEnvironmentConnectError(host.id, cause);
	}
}
