import { message as messageDialog } from "@tauri-apps/plugin-dialog";
import { useRef, useState } from "react";
import { executeSshHostRemoval } from "@/lib/agents/resourceLifecycle";
import {
	forgetSshHostBackendProfile,
	messagesStoppedWithHost,
	readSshHostRemovalPlan,
	type SshHostRemovalPlan,
	sshHostHasBackendProfile,
	sshHostRemovalSessionCount,
} from "@/lib/agents/sshHostRemovalPlan";
import { SshHostUnreachedError } from "@/lib/agents/sshHostUnreached";
import { t } from "@/lib/i18n";
import { forgetKeptOfServer } from "@/lib/ipc/keptValues";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { showErrorToast } from "@/lib/toast";

/** A removal that can't be done safely: the Host stays, and why. */
const sayHostWasKept = (error: unknown) =>
	messageDialog(t("ssh.removeHost.cleanupFailed", { error: String(error) }), {
		title: t("ssh.removeHost.failedTitle"),
		kind: "error",
	});

/** Builds the full in-place confirmation question for removing a registered SSH host. */
export function sshHostRemovalQuestion({
	hostName,
	plan,
	hasAcceptedKey,
	keepsBackend,
	messagesStopFor,
}: {
	hostName: string;
	plan: SshHostRemovalPlan;
	hasAcceptedKey: boolean;
	keepsBackend: boolean;
	messagesStopFor?: readonly string[];
}): string {
	const sessionCount = sshHostRemovalSessionCount(plan);
	const cleansUp =
		plan.projectIds.length + plan.agents.length + sessionCount > 0;
	const stopFor = keepsBackend ? messagesStopFor : undefined;
	return [
		// A key accepted in Dure goes with its Host: the question says so in its first words.
		hasAcceptedKey
			? t("ssh.removeHost.confirmWithKey", { name: hostName })
			: keepsBackend
				? t("ssh.removeHost.confirmNamed", { name: hostName })
				: t("ssh.removeHost.confirm", { name: hostName }),
		// Its backend stays, said next. This computer's profile for it goes with the Host.
		...(keepsBackend ? [t("ssh.removeHost.keepsBackend")] : []),
		...(stopFor
			? [
					stopFor.length > 0
						? t("ssh.removeHost.messagesStopAlso", {
								hosts: stopFor.join(", "),
							})
						: t("ssh.removeHost.messagesStop"),
				]
			: []),
		...(cleansUp
			? [
					t("ssh.removeHost.cleanupSummary", {
						projects: plan.projectIds.length,
						agents: plan.agents.length,
						sessions: sessionCount,
					}),
				]
			: []),
		t("ssh.removeHost.forgetKept"),
		t("ssh.removeHost.keepsRemoteData"),
	].join(" ");
}

/** Shared safe removal state and execution flow for registered SSH hosts. */
export function useSshHostRemoval() {
	/** Exact Host generation awaiting in-place removal confirmation (SOUL §6). */
	const [confirming, setConfirming] = useState<SshHostRemovalPlan | null>(null);
	const [removing, setRemoving] = useState(false);
	/** The Host asked about, once it is known to have a backend; and the other
	 * Hosts that messages from there stop for too, if they stop. */
	const [backend, setBackend] = useState<{
		readonly hostId: string;
		readonly messagesStopFor?: readonly string[];
	} | null>(null);
	/** The confirmed removal whose server could not be reached: only then can
	 * the Host go from this app alone. */
	const [unreached, setUnreached] = useState<SshHostRemovalPlan | null>(null);
	/** Set at once, before a render can disable the buttons. */
	const removalRuns = useRef(false);

	const arm = async (hostId: string) => {
		try {
			setConfirming(await readSshHostRemovalPlan(hostId));
		} catch (error) {
			await sayHostWasKept(error);
			return;
		}
		setBackend(null);
		void sshHostHasBackendProfile(hostId).then(async (has) => {
			if (!has) return;
			setBackend({ hostId });
			const messagesStopFor = await messagesStoppedWithHost(hostId);
			setBackend((shown) =>
				shown?.hostId === hostId ? { hostId, messagesStopFor } : shown,
			);
		});
	};

	const remove = async (plan: SshHostRemovalPlan, fromAppOnly = false) => {
		if (removalRuns.current) return;
		removalRuns.current = true;
		setRemoving(true);
		try {
			await executeSshHostRemoval(plan, { fromAppOnly });
			// Use the confirmed login, including for removal from this app alone.
			// Try take-back while the backend profile is still present.
			if (plan.scope.host) {
				const forgotten = await forgetKeptOfServer(plan.scope.host);
				if (!forgotten.taken || forgotten.left) {
					showErrorToast(t("spaces.locations.serverKeptLeft", { server: plan.scope.host.name || plan.scope.host.host }), { action: {
						label: t("common.openSettings"), run: () => openSettingsPage("privacy"),
					} });
				}
			}
			const left = await forgetSshHostBackendProfile(plan);
			setUnreached(null);
			if (left) {
				await messageDialog(
					t("ssh.removeHost.profileLeft", { error: left.message }),
					{ title: t("ssh.removeHost.failedTitle"), kind: "warning" },
				);
			}
		} catch (error) {
			const hostUnreached = error instanceof SshHostUnreachedError;
			setUnreached(hostUnreached ? plan : null);
			if (!hostUnreached) await sayHostWasKept(error);
		} finally {
			removalRuns.current = false;
			setRemoving(false);
			setConfirming(null);
		}
	};

	const cancel = () => setConfirming(null);
	const keepUnreached = () => setUnreached(null);

	return {
		confirming,
		removing,
		backend,
		unreached,
		arm,
		remove,
		cancel,
		keepUnreached,
	};
}
