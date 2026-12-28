import { create } from "zustand";
import { t } from "@/lib/i18n";
import { prepareRemoteGitCheckoutHelper } from "@/lib/ipc/git";
import { prepareTrustedSshTarget, remoteHmuxProvision } from "@/lib/ipc/sessions";
import { errorMessage } from "@/lib/payloadGuards";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { hostToolsFailure, hostToolsSentence } from "@/lib/ssh/hostToolsFailure";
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

/** Replaces what the Host's row says after a try that failed for `text`. */
export function failHostTools(host: SshHostConfig, text: string) {
	useDownloads.setState({ [dialledAddress(host)]: { received: 0, total: null, error: text } });
}

export const followHostTools = () =>
	listenWhenReady<HostToolsEvent>(HOST_TOOLS_EVENT, ({ payload }) => noteHostTools(payload));

/** What a Host's row says about its tools; nothing unless they are on their
 *  way or could not be downloaded. */
export function useHostToolsNote(
	host: SshHostConfig,
): { text: string; failed: boolean } | undefined {
	const download = useDownloads((all) => all[dialledAddress(host)]);
	if (!download) return undefined;
	const { received, total, error } = download;
	if (error) {
		const failure = hostToolsFailure(error);
		// **Try again** is right below, so a step that says only that is left out.
		const text =
			failure?.step === t("ssh.hostTools.notKeptStep") ? failure.message : hostToolsSentence(error);
		return { text: text ?? error, failed: true };
	}
	return {
		text: total && received
			? t("ssh.hostTools.progress", { received: formatBytes(received), total: formatBytes(total) })
			: t("ssh.hostTools.downloading"),
		failed: false,
	};
}

/** Brings the Host's tools to this app's build: whichever one was missing, the
 *  Host's row can't tell. Every window hears when they are there. */
export async function updateHostTools(hosts: readonly SshHostConfig[], host: SshHostConfig) {
	const target = await prepareTrustedSshTarget(hosts, host.id);
	let helper: { failed: unknown } | undefined;
	try {
		await prepareRemoteGitCheckoutHelper(target);
	} catch (failed) {
		// Hmux comes in the same download.
		if (hostToolsFailure(failed)) throw failed;
		helper = { failed };
	}
	try {
		await remoteHmuxProvision(target);
	} catch (error) {
		// A Host with an Hmux of its owner's keeps it, and needs only the helper.
		if (!errorMessage(error).startsWith("remote_hmux_provision_install_refused")) throw error;
	}
	if (helper) throw helper.failed;
}
