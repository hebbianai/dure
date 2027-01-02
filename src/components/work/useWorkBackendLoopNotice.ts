import { useEffect, useMemo } from "react";
import { backendProfileDisplayName } from "@/lib/agents/accountRecoveryOverview";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	backendLoopNoticeMessage,
	collectFailingBackendLoops,
	useBackendLoopDismissalStore,
	type VisibleBackendLoopNotice,
	visibleBackendLoopNotice,
} from "@/lib/work/backendLoopNotice";
import { useStore } from "@/store";

export interface WorkBackendLoopState {
	readonly notice: VisibleBackendLoopNotice | null;
	readonly message: string | null;
	readonly appVersion: string | undefined;
	dismiss(): void;
}

/** Subscribes Work to active failing backend background loops and resolves
 * remote server display names without coupling the banner component to the
 * root store. */
export function useWorkBackendLoopNotice(): WorkBackendLoopState {
	const localBackend = useBackendCompatibilityStore(
		(state) => state.localBackend,
	);
	const backends = useBackendCompatibilityStore((state) => state.backends);
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	const appVersion = useBackendCompatibilityStore(
		(state) => state.compatibility?.backend?.packageVersion,
	);
	const sshHosts = useStore((state) => state.sshHosts);
	const dismissed = useBackendLoopDismissalStore((state) => state.dismissed);
	const dismissIssues = useBackendLoopDismissalStore((state) => state.dismiss);
	const prune = useBackendLoopDismissalStore((state) => state.prune);

	const issues = useMemo(
		() => collectFailingBackendLoops(localBackend, backends),
		[localBackend, backends],
	);
	useEffect(() => {
		prune(localBackend, backends, issues);
	}, [prune, localBackend, backends, issues]);

	const notice = useMemo(
		() => visibleBackendLoopNotice(issues, dismissed),
		[issues, dismissed],
	);

	const message = useMemo(() => {
		if (!notice) return null;
		if (notice.primary.local) return backendLoopNoticeMessage(notice);
		const profile = profiles.find(
			(entry) => entry.id === notice.primary.profileId,
		);
		const serverName = profile
			? backendProfileDisplayName(
					profile,
					sshHosts,
					t("common.backend.thisComputer"),
				)
			: (sshHosts.find((host) => host.id === notice.primary.profileId)?.name ??
				notice.primary.profileId);
		return backendLoopNoticeMessage(notice, serverName);
	}, [notice, profiles, sshHosts]);

	return {
		notice,
		message,
		appVersion,
		dismiss: () => {
			if (notice) dismissIssues(notice.issues);
		},
	};
}
