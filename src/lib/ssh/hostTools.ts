import { create } from "zustand";
import { t } from "@/lib/i18n";
import { prepareTrustedSshTarget, remoteHmuxProvision } from "@/lib/ipc/sessions";
import { errorMessage } from "@/lib/payloadGuards";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { dialledAddress } from "@/lib/ssh/sshKeyAsks";
import { formatBytes } from "@/lib/usage/systemResources";
import type { SshHostConfig } from "@/types";

/** The app tells every window how far the download of a Host's tools is
 *  (`src-tauri/src/host_tools.rs`, #4117). */
const HOST_TOOLS_EVENT = "dure://ssh/host-tools";

interface HostToolsDownload {
	readonly received: number;
	readonly total: number | null;
	readonly error: string | null;
}

interface HostToolsEvent extends HostToolsDownload {
	readonly host: string;
	readonly port: number;
	readonly user: string;
	readonly done: boolean;
}

/** A download under way or failed, by the address of the Host it is for. */
const useDownloads = create<Readonly<Record<string, HostToolsDownload>>>(() => ({}));

function forget(address: string) {
	useDownloads.setState(({ [address]: _gone, ...others }) => others, true);
}

export function noteHostTools({ host, port, user, done, received, total, error }: HostToolsEvent) {
	const address = dialledAddress({ host, port, user });
	if (done) forget(address);
	else useDownloads.setState({ [address]: { received, total, error } });
}

export const followHostTools = () =>
	listenWhenReady<HostToolsEvent>(HOST_TOOLS_EVENT, ({ payload }) => noteHostTools(payload));

const FAILURE = /host_tools_(unreachable|wrong|not_kept): /;
const KEYS = { unreachable: "unreachable", wrong: "wrong", not_kept: "notKept" } as const;

/** Why a Host's tools could not be downloaded and what to do, when that is
 *  what `error` reports. */
export function hostToolsFailure(error: unknown): { message: string; step: string } | undefined {
	const reason = FAILURE.exec(errorMessage(error))?.[1] as keyof typeof KEYS | undefined;
	return reason && {
		message: t(`ssh.hostTools.${KEYS[reason]}`),
		step: t(`ssh.hostTools.${KEYS[reason]}Step`),
	};
}

/** What a Host's row says about its tools; nothing unless they are on their
 *  way or could not be downloaded. */
export function useHostToolsNote(host: SshHostConfig): { text: string; failed: boolean } | undefined {
	const download = useDownloads((all) => all[dialledAddress(host)]);
	if (!download) return undefined;
	const { received, total, error } = download;
	if (error) return { text: hostToolsFailure(error)?.message ?? error, failed: true };
	return {
		text: total && received
			? t("ssh.hostTools.progress", { received: formatBytes(received), total: formatBytes(total) })
			: t("ssh.hostTools.downloading"),
		failed: false,
	};
}

/** Brings the Host's tools to this app's build. */
export async function updateHostTools(hosts: readonly SshHostConfig[], host: SshHostConfig) {
	await remoteHmuxProvision(await prepareTrustedSshTarget(hosts, host.id));
	// Another computer may have brought them there meanwhile.
	forget(dialledAddress(host));
}
