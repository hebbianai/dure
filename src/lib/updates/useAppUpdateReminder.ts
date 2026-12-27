import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import { t, tAround } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { appUpdateCheckSnapshot, subscribeAppUpdateChecks } from "@/lib/platform/updater";
import { type AppUpdateReminder, planAppReminder } from "@/lib/updates/appUpdateReminder";
import { appReleaseMessageKey, performUpdateNoticeAction, type UpdateNoticeSnapshot } from "@/lib/updates/updateNotice";
import { useStore } from "@/store";

// Only the open state belongs to the window. It survives a WebView reload,
// unlike a restart. The times themselves always come from settings.
const OPEN = "dure:open-update-reminder";

function readOpenVersion() {
	try {
		return sessionStorage.getItem(OPEN);
	} catch {
		return null;
	}
}

export function useAppUpdateReminder(main: boolean, updates: UpdateNoticeSnapshot, held: boolean) {
	const version = useBackendCompatibilityStore((s) => main && s.compatibility?.backend?.packageVersion);
	const saved = useStore((s) => s.uiPrefs.appUpdateReminder);
	const [open, setOpen] = useState(() => main ? readOpenVersion() : null);
	const check = useSyncExternalStore(subscribeAppUpdateChecks, appUpdateCheckSnapshot);
	const hadOffer = useRef(false);
	// Only the first uninterrupted appearance is live. Restoring the same
	// line after a question, a hidden window or a reload stays silent.
	const [announcing, setAnnouncing] = useState(false);
	const notice = updates.notices.find((item) => item.importance === "application");
	const release = notice?.appRelease;
	const waiting = notice && notice.phase !== "running" && !notice.primaryAction.disabled;
	const now = Date.now();
	const plan = version ? planAppReminder(saved, version, waiting ? release?.version : undefined, now) : null;
	const continuing = open === version && saved?.version === version && saved.shownAt !== undefined;
	const record = plan?.record;

	function remember(value: string | null) {
		setOpen(value);
		try {
			if (value) sessionStorage.setItem(OPEN, value);
			else sessionStorage.removeItem(OPEN);
		} catch {
			// Storage unavailable: keep the line until this page unloads.
		}
	}

	// Stamp both ends. If the app stops with the line still open, only the
	// first stamp exists. A close or an install starts a fresh quiet day.
	function stamp(record: AppUpdateReminder, showing: boolean) {
		const state = useStore.getState();
		if (state.uiPrefs.appUpdateReminder !== saved) return;
		setAnnouncing(showing);
		remember(showing ? record.version : null);
		state.setUiPrefs({ appUpdateReminder: { ...record, shownAt: Date.now() } });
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

	if (held || !plan || plan.dueAt === null || !(continuing || plan.due) || !notice || !release) return null;
	const shown = () => stamp(plan.record, true);
	const dismiss = () => stamp(plan.record, false);
	const [before, after] = tAround(appReleaseMessageKey(release), "version");
	return {
		silent: continuing && !announcing,
		observe: continuing ? undefined : (node: HTMLDivElement | null) => {
			if (!node) return;
			if (typeof IntersectionObserver === "undefined") return shown();
			const observer = new IntersectionObserver(([entry]) => {
				if (node.isConnected && entry.isIntersecting && document.visibilityState === "visible") shown();
			});
			observer.observe(node);
			return () => observer.disconnect();
		},
		before,
		version: release.version,
		after,
		label: t(release.installed ? "platform.updater.restart" : "platform.updater.installRestart"),
		dismiss,
		install: () => {
			dismiss();
			void performUpdateNoticeAction(notice.sourceRef);
		},
	};
}
