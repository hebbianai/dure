import { parseBackendPresentationTarget, type SshBackendPresentationTarget } from "@/lib/cli/backendPresentationTarget";
import { asRecord } from "@/lib/payloadGuards";

export function appServerTarget(value: unknown, profile: string): SshBackendPresentationTarget {
	const fail = (): never => { throw new TypeError("Invalid app server"); };
	const target = parseBackendPresentationTarget(asRecord(value) ?? {}, fail);
	if (target.source !== "ssh" || target.hostId !== profile) return fail();
	return target;
}
