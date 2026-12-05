import {
	BACKEND_FEATURES,
	backendSupports,
	sshConfigAliasRoute,
} from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";

/** Refuses an SSH config alias that connections would not reach the way
 *  `ssh <alias>` does: one OpenSSH cannot resolve, or one routed through a
 *  proxy this platform cannot follow. The backend decides from `ssh -G`, as
 *  every connection to the Host will. A backend that predates routes dials
 *  as it always did, so there is nothing to refuse. */
export async function requireFollowableSshConfigAlias(
	alias: string,
): Promise<void> {
	if (!(await backendSupports(BACKEND_FEATURES.sshConfigAliasRoute))) return;
	let report: Awaited<ReturnType<typeof sshConfigAliasRoute>>;
	try {
		report = await sshConfigAliasRoute(alias);
	} catch (error) {
		throw Object.assign(new Error(errorMessage(error)), {
			code: "ssh_config_route_unavailable",
		});
	}
	if (report.refusal) {
		throw Object.assign(new Error(report.refusal), {
			code: "ssh_config_route_unsupported",
		});
	}
}
