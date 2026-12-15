import { t } from "@/lib/i18n";
import {
	type DureBackendReachFailure,
	dureBackendReachFailure,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";
import type { SshHostConfig } from "@/types";

const SENTENCES: Record<DureBackendReachFailure, string> = {
	unreachable: "agents.hostBackend.unreachable",
	replaced: "agents.hostBackend.replaced",
	outdated: "agents.hostBackend.outdated",
};

/** A Host's backend never took the request. It says so in words that name the
 * Host and the way out; the code and details stay the transport's, so callers
 * retry and report as they do for the original. */
class HostBackendUnavailableError extends Error {
	readonly code: unknown;
	readonly details: unknown;

	constructor(
		host: Pick<SshHostConfig, "name">,
		reason: DureBackendReachFailure,
		readonly cause: unknown,
	) {
		super(t(SENTENCES[reason], { host: host.name }));
		this.name = "HostBackendUnavailableError";
		const failure = asRecord(cause);
		this.code = failure?.code;
		this.details = failure?.details;
	}
}

/** Runs `work` on the backend of `host`. A failure to reach that backend names
 * the Host; every other failure passes through as it is. */
export async function onHostBackend<T>(
	host: Pick<SshHostConfig, "name"> | undefined,
	work: () => Promise<T>,
): Promise<T> {
	try {
		return await work();
	} catch (error) {
		const reason = host && dureBackendReachFailure(error);
		throw reason ? new HostBackendUnavailableError(host, reason, error) : error;
	}
}
