// What an update brought (#5714), over the canned backend of `pnpm ui:capture`:
// the line in the corner, the What's new dialog and its place in Settings.
// `?scene=` picks the state (`-ko` renders in Korean).
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { WhatsNewDialog } from "@/components/settings/WhatsNewDialog";
import { AppUpdatesSection } from "@/components/settings/AppUpdatesSection";
import { Toaster } from "@/components/Toaster";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { classifyAppCompatibility } from "@/lib/platform/backendCompatibility";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { frontendRuntimeObservation } from "@/lib/platform/frontendRuntimeObservation";
import type { WhatsNewEntry } from "@/lib/updates/whatsNew";
import { whatsNewEntries } from "@/lib/updates/whatsNewEntries";
import { useStore } from "@/store";
import { ENTRIES } from "./whats-new.fixture-entries";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "line";
const lang = asked.endsWith("-ko") ? "ko" : "en";
const scene = asked.replace(/-ko$/, "");
const version = "0.3.179";
const since = scene === "short" ? "0.3.176" : scene === "internal" ? "0.3.178" : "0.3.161";

/** Presses Show all, as a person does. */
function ShowAll() {
	useEffect(() => {
		const timer = setInterval(() => {
			const button = document.querySelector<HTMLElement>('[role="dialog"] > button[data-variant="outline"]');
			if (!button) return;
			clearInterval(timer);
			button.click();
		}, 50);
		return () => clearInterval(timer);
	}, []);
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
	(whatsNewEntries as WhatsNewEntry[]).push(...(scene === "internal" ? [] : ENTRIES));
	useStore.getState().setUiPrefs({
		onboardingDismissed: true,
		appUpdateReminder: { version, since, firstSeenAt: Date.now(), unsaid: true },
	});
	useBackendCompatibilityStore.setState({
		compatibility: classifyAppCompatibility(frontendRuntimeObservation, {
			name: "Dure", protocolVersion: 1, buildId: version, packageVersion: version, features: [],
		}),
	});
	createRoot(document.getElementById("root") as HTMLElement).render(
		<main className="min-h-screen bg-background p-6 text-foreground">
			{scene.endsWith("line") ? (
				<Toaster />
			) : scene === "settings" ? (
				<AppUpdatesSection />
			) : (
				<WhatsNewDialog version={version} open onOpenChange={() => {}} />
			)}
			{scene === "all" && <ShowAll />}
		</main>,
	);
}

void render();
