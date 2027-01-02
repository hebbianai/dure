import { useEffect, useState } from "react";
import { t, tAround } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { worktreeReleaseProfile } from "@/lib/platform/worktreeReleaseProfile";
import { keepOpenLine, readOpenLine, whenLineShown } from "@/lib/updates/updateLine";
import { useWhatsNew } from "@/lib/updates/useWhatsNew";
import { useStore } from "@/store";

const OPEN = "dure:open-installed-update";

/** "Dure {version} is installed", once after each update. The line counts as
 * said when it was on screen; until somebody closes it, it only steps aside
 * for what comes first. `ready`, the line about a newer version, ends it. */
export function useInstalledUpdate(main: boolean, held: boolean, ready: boolean, openWhatsNew: () => void) {
	const version = useBackendCompatibilityStore((s) => main && s.compatibility?.backend?.packageVersion);
	const saved = useStore((s) => s.uiPrefs.appUpdateReminder);
	const [open, setOpen] = useState(() => (main ? readOpenLine(OPEN) : null));
	const [announcing, setAnnouncing] = useState(false);
	const record = version && saved?.version === version && !worktreeReleaseProfile() ? saved : undefined;
	const due = !!record && (record.unsaid === true || open === version);
	const takesCorner = due && !held && !ready;
	const whatsNew = useWhatsNew(version || null, takesCorner);

	function say(showing: boolean) {
		const state = useStore.getState();
		if (!record || state.uiPrefs.appUpdateReminder !== saved) return;
		setAnnouncing(showing);
		setOpen(showing ? record.version : null);
		keepOpenLine(OPEN, showing ? record.version : null);
		if (record.unsaid) state.setUiPrefs({ appUpdateReminder: { ...record, unsaid: undefined } });
	}

	useEffect(() => {
		if (held) setAnnouncing(false);
		if (!ready || !open) return;
		setOpen(null);
		keepOpenLine(OPEN, null);
	}, [held, ready, open]);

	// The corner is taken while the list loads, so nothing flashes before it.
	if (!takesCorner || !whatsNew) return { version: version || null, takesCorner, line: null };
	const [before, after] = tAround("platform.updater.installed", "version");
	return {
		version: record.version,
		takesCorner,
		line: {
			silent: open === version && !announcing,
			observe: open === version ? undefined : whenLineShown(() => say(true)),
			before,
			version: record.version,
			after,
			label: whatsNew.entries.length > 0 ? t("platform.whatsNew.title") : undefined,
			dismiss: () => say(false),
			run: () => {
				say(false);
				openWhatsNew();
			},
		},
	};
}
