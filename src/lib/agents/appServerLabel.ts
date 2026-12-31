import type { SshBackendPresentationTarget } from "@/lib/cli/backendPresentationTarget";
import { serverName } from "@/lib/team/direct/directServers";
import type { SshHostConfig } from "@/types";

// Each name in a localized sentence has its own writing direction. No
// directional control in a project ID can end the isolation early.
export function appName(value: string) {
	return `\u2068${value.replace(/[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu, "")}\u2069`;
}

export function appServerLabel(target: SshBackendPresentationTarget, hosts: readonly SshHostConfig[]) {
	return appName(serverName(target, hosts));
}
