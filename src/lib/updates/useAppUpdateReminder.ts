import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import { t, tAround } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { appUpdateCheckSnapshot, subscribeAppUpdateChecks } from "@/lib/platform/updater";
import { type AppUpdateReminder, planAppReminder } from "@/lib/updates/appUpdateReminder";
import { keepOpenLine, readOpenLine, whenLineShown } from "@/lib/updates/updateLine";
import { type InstalledLine, useInstalledLineComes } from "@/lib/updates/useInstalledUpdate";
import { appReleaseMessageKey, performUpdateNoticeAction, type UpdateNoticeSnapshot } from "@/lib/updates/updateNotice";
import { useStore } from "@/store";

const OPEN = "dure:open-update-reminder";

/** Whether what is stored shows that somebody used Dure before this start. */
function usedDure({ projects, agents, sshHosts, uiPrefs }: ReturnType<typeof useStore.getState>): boolean {
	return !!uiPrefs.onboardingDismissed || [projects, agents, sshHosts].some((list) => list.length > 0);
}

/** "Dure {version} is ready", at most once a day. What the running version
 * brought comes first: this line waits until that one was on screen, for its
 * first minutes, and while its list is open. Its own list, what the newer
 * version brings, leaves the line in place, and stays open while the window
 * is out of sight behind a pull request. */
export function useAppUpdateReminder(
	main: boolean,
	updates: UpdateNoticeSnapshot,
	installed: InstalledLine,
	{ visible, covered }: { visible: boolean; covered: boolean },
) {
	const version = useBackendCompatibilityStore((s) => main && s.compatibility?.backend?.packageVersion);
	const saved = useStore((s) => s.uiPrefs.appUpdateReminder);
	const [open, setOpen] = useState(() => main ? readOpenLine(OPEN) : null);
	// Read as the window starts, before a first run adds anything.
	const [usedBefore] = useState(() => usedDure(useStore.getState()));
	const check = useSyncExternalStore(subscribeAppUpdateChecks, appUpdateCheckSnapshot);
	const hadOffer = useRef(false);
	// Only the first uninterrupted appearance is live. Restoring the same
	// line after a question, a hidden window or a reload stays silent.
	const [announcing, setAnnouncing] = useState(false);
	const [listOpen, setListOpen] = useState(false);
	const notice = updates.notices.find((item) => item.importance === "application");
	const release = notice?.appRelease;
	const waiting = notice && notice.phase !== "running" && !notice.primaryAction.disabled;
	const now = Date.now();
	const plan = version ? planAppReminder(saved, version, waiting ? release?.version : undefined, now, performance.now() - installed.saidAt, usedBefore) : null;
	const continuing = open === version && saved?.version === version && saved.shownAt !== undefined;
	const record = plan?.record;
	const held = useInstalledLineComes(record?.unsaid) || installed.listOpen || covered || (!visible && !listOpen);

	function remember(value: string | null) {
		setOpen(value);
		keepOpenLine(OPEN, value);
	}

	// Stamp both ends. If the app stops with the line still open, only the
	// first stamp exists. A close or an install starts a fresh quiet day.
	// This line is the newer one: what it follows needs no line of its own.
	function stamp(record: AppUpdateReminder, showing: boolean) {
		const state = useStore.getState();
		if (state.uiPrefs.appUpdateReminder !== saved) return;
		setAnnouncing(showing);
		remember(showing ? record.version : null);
		state.setUiPrefs({ appUpdateReminder: { ...record, unsaid: undefined, shownAt: Date.now() } });
	}

	useEffect(() => {
		// An empty queue on reload says nothing until the feed answers.
		const withdrawn = !notice && (hadOffer.current || check === "current");
		hadOffer.current = !!notice;
		if (continuing && record && notice && !waiting) {
			// The person started the update from the card or Settings.
			stamp(record, false);
			return;
		}
		if (record && record !== saved && useStore.getState().uiPrefs.appUpdateReminder === saved) {
			useStore.getState().setUiPrefs({ appUpdateReminder: record });
		}
		if (open && (withdrawn || (version && open !== version))) remember(null);
	}, [record, saved, open, version, notice, waiting, continuing, check]);

	useEffect(() => {
		if (held || !waiting) setAnnouncing(false);
	}, [held, waiting]);

	// Timers can pause during sleep. Read wall time again when the window
	// comes back, including a return while the document stayed visible.
	const [, refresh] = useReducer((tick) => tick + 1, 0);
	const deadline = plan && !plan.due && !continuing ? plan.dueAt : null;
	useEffect(() => {
		if (deadline === null) return;
		const timer = window.setTimeout(refresh, Math.max(0, deadline - now));
		window.addEventListener("focus", refresh);
		window.addEventListener("pageshow", refresh);
		document.addEventListener("visibilitychange", refresh);
		return () => {
			window.clearTimeout(timer);
			window.removeEventListener("focus", refresh);
			window.removeEventListener("pageshow", refresh);
			document.removeEventListener("visibilitychange", refresh);
		};
	}, [deadline, now]);

	const shows = !held && (continuing || plan?.due === true) && !!release;
	const listed = shows && !!release?.whatsNew;
	useEffect(() => {
		if (!listed) setListOpen(false);
	}, [listed]);

	if (!shows || !plan || plan.dueAt === null || !notice) return null;
	const shown = () => stamp(plan.record, true);
	const dismiss = () => stamp(plan.record, false);
	const [before, after] = tAround(appReleaseMessageKey(release), "version");
	return {
		silent: continuing && !announcing,
		observe: continuing ? undefined : whenLineShown(shown),
		before,
		version: release.version,
		after,
		label: t(release.installed ? "platform.updater.restart" : "platform.updater.installRestart"),
		dismiss,
		/** Absent when the feed doesn't say what the version brings. */
		list: release.whatsNew && { ...release.whatsNew, open: listOpen, onOpenChange: setListOpen },
		run: () => {
			dismiss();
			void performUpdateNoticeAction(notice.sourceRef);
		},
	};
}
