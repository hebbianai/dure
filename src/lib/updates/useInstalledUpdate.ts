import { type Dispatch, type SetStateAction, useEffect, useState } from "react";
import { t, tAround } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { worktreeReleaseProfile } from "@/lib/platform/worktreeReleaseProfile";
import { keepOpenLine, readOpenLine, whenLineShown } from "@/lib/updates/updateLine";
import { useWhatsNew } from "@/lib/updates/useWhatsNew";
import { useStore } from "@/store";

const OPEN = "dure:open-installed-update";

/** What the line about a newer version has to know of this one. */
export interface InstalledLine {
	listOpen: boolean;
	/** When it was first on screen, on the `performance.now()` clock. */
	saidAt: number;
}

/** How this computer's backend starts, as far as this line waits for it. */
function useStart() {
	return usePreviousBackendStore(({ shown }) => (shown.updatingData ? "starting" : shown.start));
}

/** Whether a line that was not said yet can still come. */
export function useInstalledLineComes(unsaid: boolean | undefined): boolean {
	const start = useStart();
	return unsaid === true && start !== "failed" && !worktreeReleaseProfile();
}

/** "Dure {version} is installed", once after each update. The line counts as
 * said when it was on screen; until somebody closes it, it only steps aside
 * for what comes first, `covered`. `ready`, the line about a newer version,
 * ends it, and so does opening its list: the line then stays only to hold the
 * list, also while the window is out of sight behind a pull request. What
 * `ready` waits for is the caller's: the list, and the minutes after the line
 * was first on screen.
 *
 * A new line waits until this computer's backend is up (#4418), and keeps the
 * corner for itself meanwhile. One that was said stays through a restart. */
export function useInstalledUpdate(
	main: boolean,
	{ visible, covered, ready }: { visible: boolean; covered: boolean; ready: boolean },
	[{ listOpen }, setLine]: [InstalledLine, Dispatch<SetStateAction<InstalledLine>>],
) {
	const version = useBackendCompatibilityStore((s) => main && s.compatibility?.backend?.packageVersion);
	const saved = useStore((s) => s.uiPrefs.appUpdateReminder);
	const [open, setOpen] = useState(() => (main ? readOpenLine(OPEN) : null));
	const [announcing, setAnnouncing] = useState(false);
	const record = version && saved?.version === version && !worktreeReleaseProfile() ? saved : undefined;
	const due = !!record && (record.unsaid === true || open === version);
	const held = covered || (!visible && !listOpen);
	const start = useStart();
	const unsaid = record?.unsaid === true;
	const takesCorner = due && !held && !ready && !(unsaid && start === "failed");
	const shows = takesCorner && (!unsaid || start === "up");
	const whatsNew = useWhatsNew(version || null, shows);

	function say(showing: boolean) {
		const state = useStore.getState();
		if (!record || state.uiPrefs.appUpdateReminder !== saved) return;
		setAnnouncing(showing);
		setOpen(showing ? record.version : null);
		keepOpenLine(OPEN, showing ? record.version : null);
		if (!record.unsaid) return;
		setLine((line) => ({ ...line, saidAt: performance.now() }));
		state.setUiPrefs({ appUpdateReminder: { ...record, unsaid: undefined } });
	}

	useEffect(() => {
		if (held) setAnnouncing(false);
		if (!(ready && open) && !(covered && listOpen)) return;
		setOpen(null);
		setLine((line) => ({ ...line, listOpen: false }));
		keepOpenLine(OPEN, null);
	}, [held, covered, ready, open, listOpen, setLine]);

	// The corner is taken while the list loads, so nothing flashes before it.
	if (!shows || !whatsNew) return { takesCorner, line: null };
	const [before, after] = tAround("platform.updater.installed", "version");
	return {
		takesCorner,
		line: {
			silent: open === version && !announcing,
			observe: open === version ? undefined : whenLineShown(() => say(true)),
			before,
			version: record.version,
			after,
			label: t("platform.whatsNew.title"),
			dismiss: () => say(false),
			/** Absent in a build without a list. */
			list: whatsNew.listed
				? {
						open: listOpen,
						onOpenChange: (next: boolean) => {
							say(next);
							setLine((line) => ({ ...line, listOpen: next }));
							if (next) keepOpenLine(OPEN, null);
						},
					}
				: undefined,
		},
	};
}
