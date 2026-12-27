import {
	assertSshHostRemovalBackends,
	type SshHostRemovalPlan,
} from "@/lib/agents/sshHostRemovalPlan";
import { DureBackendRequestError, dureBackendGatewayNotFound } from "@/lib/ipc/dureBackend";
import { errorMessage } from "@/lib/payloadGuards";
import { sshHostUnreached } from "@/lib/ssh/sshHostTrust";

/** The app's native refusal begins with it, and its own check throws it alone. */
const HOST_UNTRUSTED = "remote_hmux_host_untrusted";

/** Failures of a stop after which its server may be gone. None proves it:
 * `ssh` ends the same way for a server it can't reach and for one that refuses
 * the key or the login, and a request that ran out of time may have arrived.
 * So each only has the server asked for its key (`sshHostUnreached`). Every
 * code not listed, a new one too, is another failure. */
const MAY_NOT_HAVE_REACHED: ReadonlySet<string> = new Set([
	// The backend's transport: `ssh` failed, its route did, or no answer came.
	"backend_transport_ssh_failed",
	"backend_transport_ssh_route_failed",
	"backend_transport_timeout",
	// The app's own SSH: no session began, a phase of it ran out of time, or a
	// jump host before the server stopped it.
	"hmux_ssh_unreachable",
	"hmux_ssh_timed_out",
	"hmux_ssh_jump_host_failed",
	// No key is trusted for the server, so nothing was dialled.
	"backend_transport_host_key_not_pinned",
	HOST_UNTRUSTED,
]);

/** The code a native refusal begins with, as `hmux_ssh_unreachable: …`. */
const NATIVE_CODE = /^[a-z0-9]+(?:_[a-z0-9]+)+(?=:|$)/;

/** Whether `error`, which a stop on a server failed with, leaves open that the
 * server was never reached. The app's SSH gives a code to every command it
 * sent, so a refusal without one is of a command that never left. */
export function stopMayNotHaveReached(error: unknown): boolean {
	if (typeof error === "string") {
		const code = NATIVE_CODE.exec(error)?.[0];
		return code === undefined || MAY_NOT_HAVE_REACHED.has(code);
	}
	if (error instanceof Error && error.message === HOST_UNTRUSTED) return true;
	return (
		error instanceof DureBackendRequestError &&
		MAY_NOT_HAVE_REACHED.has(error.code) &&
		!dureBackendGatewayNotFound(error)
	);
}

/** The Host was kept because its server could not be reached to stop its
 * agents: only then may it be removed from this app alone. */
export class SshHostUnreachedError extends Error {
	constructor(readonly cause: unknown) {
		super(errorMessage(cause));
		this.name = "SshHostUnreachedError";
	}
}

/** Runs a step that asks the Host's server to stop its agents. A failure to
 * reach that server is told apart as an `SshHostUnreachedError`; one that
 * can't be proven, and any other, passes as it is. A file on this computer that
 * can't be read comes first: it refuses the removal from this app only too. */
export async function onSshHostServer<T>(
	plan: SshHostRemovalPlan,
	step: () => Promise<T>,
): Promise<T> {
	try {
		return await step();
	} catch (error) {
		if (!plan.scope.host || !stopMayNotHaveReached(error)) throw error;
		await assertSshHostRemovalBackends(plan);
		throw (await sshHostUnreached(plan.scope.host))
			? new SshHostUnreachedError(error)
			: error;
	}
}
