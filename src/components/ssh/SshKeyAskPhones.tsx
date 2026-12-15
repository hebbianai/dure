import { usePublishSshKeyAskHosts } from "@/components/ssh/useSshKeyAskState";
import type { SshKeyAsk } from "@/lib/ipc";

/** Tells the app, for the person's own paired phones, which Hosts' keys wait
 *  on them. It draws nothing; the main window mounts it beside the corner
 *  card, so what changes here renders nothing else. */
export function SshKeyAskPhones({ waiting }: { waiting: readonly SshKeyAsk[] }) {
	usePublishSshKeyAskHosts(waiting);
	return null;
}
