// What an update brought, or will bring (#5714), over the canned backend of
// `pnpm ui:capture`: the line in the corner, the list that it opens and the
// same list in Settings and in the update card. `?scene=` picks the state; its
// end picks the language (`-ko` renders in Korean).
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { AppUpdatesSection } from "@/components/settings/AppUpdatesSection";
import { Toaster } from "@/components/Toaster";
import { ensureLangLoaded, type Lang, setLang } from "@/lib/i18n";
import { AppUpdate } from "@/lib/ipc/appUpdateFeed";
import { classifyAppCompatibility } from "@/lib/platform/backendCompatibility";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { frontendRuntimeObservation } from "@/lib/platform/frontendRuntimeObservation";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { openUpdateCard } from "@/lib/updates/updateNotice";
import type { WhatsNewEntry } from "@/lib/updates/whatsNew";
import { whatsNewEntries } from "@/lib/updates/whatsNewEntries";
import { useStore } from "@/store";
import { ENTRIES } from "./whats-new.fixture-entries";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "line";
const lang = (/-(ko|ja|zh|es|fr|pt)$/.exec(asked)?.[1] ?? "en") as Lang;
const scene = asked.replace(/-(?:ko|ja|zh|es|fr|pt)$/, "");
/** The line, the list and the card about a newer version. */
const ready = /^(?:narrow-)?(?:ready|card)/.test(scene);
const version = ready ? "0.3.176" : "0.3.179";
/** "three" is three versions with two groups, the other scenes eighteen versions. */
const since = ready ? undefined : scene === "three" ? "0.3.176" : scene === "internal" ? "0.3.178" : "0.3.161";
const entries =
	scene === "three" || ready
		? ENTRIES.filter(({ area }) => area === "work" || area === "phone").map((entry, at) => ({ ...entry, version: `0.3.${179 - Math.min(2, Math.floor(at / 6))}` }))
		: scene === "internal"
			? ENTRIES.filter((entry) => entry.version !== version)
			: ENTRIES;

/** Opens the line's list as a person does, and then each group's rest. */
function Press({ unfold }: { unfold: boolean }) {
	useEffect(() => {
		const timer = setInterval(() => {
			const button = document.querySelector<HTMLElement>(
				'[aria-haspopup="dialog"][data-state="closed"], details:not([open]) > summary, [role="dialog"] section button[data-variant="ghost"]',
			);
			if (!button) return;
			if (!unfold) clearInterval(timer);
			button.click();
		}, 50);
		return () => clearInterval(timer);
	}, [unfold]);
	return null;
}

/** The canned backend answers for another version than this update's. */
function answerWithVersion() {
	const tauri = (window as unknown as { __TAURI_INTERNALS__: { invoke: (name: string, ...rest: unknown[]) => Promise<unknown> } })
		.__TAURI_INTERNALS__;
	const answer = tauri.invoke;
	tauri.invoke = async (name, ...rest) => {
		const answered = await answer(name, ...rest);
		return name === "app_caps" ? { ...(answered as object), packageVersion: version } : answered;
	};
}

async function render() {
	answerWithVersion();
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;
	// A page served from the checkout has an empty list: fill it as a build does.
	(whatsNewEntries as WhatsNewEntry[]).push(...entries);
	useStore.getState().setUiPrefs({
		onboardingDismissed: true,
		appUpdateReminder: ready ? { version } : { version, since, unsaid: true },
	});
	usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start: "up" } });
	useBackendCompatibilityStore.setState({
		compatibility: classifyAppCompatibility(frontendRuntimeObservation, {
			name: "Dure", protocolVersion: 1, buildId: version, packageVersion: version, features: [],
		}),
	});
	if (ready) {
		// The line stays away for the first ten minutes after Dure started.
		const clock = performance.now.bind(performance);
		performance.now = () => clock() + 3_600_000;
		const update = new AppUpdate({ rid: 1, currentVersion: version, version: "0.3.179", whatsNew: entries });
		new AppUpdateSession("dure.app", update, async () => {}).publish();
		if (scene.startsWith("card")) openUpdateCard();
	}
	createRoot(document.getElementById("root") as HTMLElement).render(
		<main className="min-h-screen bg-background p-6 text-foreground">
			{scene === "settings" ? <AppUpdatesSection /> : <Toaster />}
			{scene !== "settings" && !scene.endsWith("line") && <Press unfold={scene === "all"} />}
		</main>,
	);
}

void render();
