import { t } from "@/lib/i18n";
import {
	type DureBackendReachFailure,
	dureBackendGatewayNotFound,
	dureBackendReachFailure,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";
import {
	recheckBackends,
	useBackendCompatibilityStore,
} from "@/lib/platform/backendCompatibilityStore";
import type { SshHostConfig } from "@/types";

type HostBackendFailure = DureBackendReachFailure | "gone";

const SENTENCES: Record<HostBackendFailure, string> = {
	gone: "agents.hostBackend.gone",
	unreachable: "agents.hostBackend.unreachable",
	replaced: "agents.hostBackend.replaced",
	outdated: "agents.hostBackend.outdated",
	moved: "agents.hostBackend.moved",
	shared: "agents.hostBackend.shared",
};

/** A Host's backend never took the request. It says so in words that name the
 * Host and the way out; the code and details stay the transport's, so callers
 * retry and report as they do for the original. */
class HostBackendUnavailableError extends Error {
	readonly code: unknown;
	readonly details: unknown;

	constructor(
		host: Pick<SshHostConfig, "name">,
		reason: HostBackendFailure,
		readonly cause: unknown,
	) {
		super(t(SENTENCES[reason], { host: host.name }));
		this.name = "HostBackendUnavailableError";
		const failure = asRecord(cause);
		this.code = failure?.code;
		this.details = failure?.details;
	}
}

/** Whether Settings → Backends says the backend of profile `profileId` is
 * gone: its row's own answer, not another check (#2245). */
function saidGone(profileId: string | undefined): boolean {
	return useBackendCompatibilityStore
		.getState()
		.backends.some(
			(backend) => backend.profileId === profileId && backend.kind === "gone",
		);
}

/** Runs `work` on the backend of `host`, which profile `profileId` reaches
 * once that is known. A failure to reach that backend names the Host, and
 * Settings → Backends, where the way out is, reads its state again. Every
 * other failure passes through as it is. */
export async function onHostBackend<T>(
	host: Pick<SshHostConfig, "name"> | undefined,
	work: () => Promise<T>,
	profileId?: string,
): Promise<T> {
	try {
		return await work();
	} catch (error) {
		const failure = host && dureBackendReachFailure(error);
		if (!failure) throw error;
		// This request, too, found no Dure there: the server may be off now.
		const reason =
			dureBackendGatewayNotFound(error) && saidGone(profileId)
				? "gone"
				: failure;
		recheckBackends();
		throw new HostBackendUnavailableError(host, reason, error);
	}
}
