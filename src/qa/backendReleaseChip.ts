import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { observeDureBackendRelease } from "@/lib/ipc/dureBackendRelease";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { OlderBackendRelease } from "@/lib/platform/backendReleaseWatch";
import { qaLog } from "@/lib/qa/qaLog";
import { useStore } from "@/store";

/** Inside the real App in WKWebView: the title bar's notice for configured
 * backends on an older Dure release than the app (#1136). The client adds
 * profiles to the disposable catalog between stages; they are pinned
 * without `backend.release.v1`, as a profile added from a backend before the
 * release report is, so the app's own watch finds them through the real
 * transport. Stages: none older, one older, four older, and (seeded into the
 * store, as no released backend reports an older version yet) backends that
 * name their versions. */
type Stage = "empty" | "few" | "many" | "versions";

const STAGES: readonly Stage[] = ["empty", "few", "many", "versions"];
const THEMES = ["light", "dark"] as const;
const OLDER_PROFILES: Record<Exclude<Stage, "versions">, number> = {
	empty: 0,
	few: 1,
	many: 4,
};

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(
	message: string | (() => string),
	ready: () => boolean | Promise<boolean>,
	timeoutMs = 150_000,
) {
	const deadline = performance.now() + timeoutMs;
	while (!(await ready())) {
		if (performance.now() >= deadline)
			throw new Error(typeof message === "string" ? message : message());
		await new Promise((done) => setTimeout(done, 100));
	}
}

async function marker(path: string): Promise<string | null> {
	try {
		return (await readFile(path)).content.trim();
	} catch {
		return null;
	}
}

function dismissNotices() {
	const close = JSON.stringify(t("common.close"));
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label=${close}]`,
	)) {
		button.click();
	}
}

const releaseChip = () =>
	document.querySelector<HTMLElement>(
		'[data-backend-notice="backend-release"]',
	);
const tooltip = () =>
	document.querySelector<HTMLElement>('[data-slot="tooltip-content"]');

/** Tab moves focus to the chip, which opens its tooltip. The QA window takes
 * no focus of its own, so when focus() fires no focus event the probe
 * delivers the one a focused window would. */
function openTooltip(chip: HTMLElement) {
	if (chip.getAttribute("data-state")?.endsWith("open")) return;
	const key = (type: string) =>
		document.body.dispatchEvent(
			new KeyboardEvent(type, { key: "Tab", bubbles: true, cancelable: true }),
		);
	key("keydown");
	chip.focus();
	if (!chip.getAttribute("data-state")?.endsWith("open"))
		chip.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
	key("keyup");
}

/** Ask the app's watch for a pass now instead of at its next minute. */
const requestPass = () => document.dispatchEvent(new Event("visibilitychange"));

function seededVersions(appVersion: string): OlderBackendRelease[] {
	return [
		{ profileId: "build-vm", version: "0.2.63", appVersion },
		{ profileId: "gpu-box", version: "0.2.80", appVersion },
		{ profileId: "staging", version: null, appVersion },
	];
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-backend-release-chip.") && home.endsWith("/home"),
		"Backend release QA escaped its disposable HOME",
	);
	await waitFor("The app did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	await waitFor(
		"The app's version was not read",
		() => !!useBackendCompatibilityStore.getState().compatibility?.backend,
	);
	const appVersion = useBackendCompatibilityStore.getState().compatibility
		?.backend?.packageVersion as string;
	const local = await observeDureBackendRelease(
		await resolveSelectedDureBackendRouteAuthority("local"),
	);
	report("started", { appVersion, local });

	for (const stage of STAGES) {
		await waitFor(
			`The client did not prepare ${stage}`,
			async () => (await marker(`${home}/backend-release-stage`)) === stage,
			300_000,
		);
		const seeded = stage === "versions" ? seededVersions(appVersion) : null;
		const expected = seeded?.length ?? OLDER_PROFILES[stage as "empty"];
		// The app's own pass would replace the seed; put it back before React
		// renders the replacement.
		const keepSeed = seeded
			? useBackendCompatibilityStore.subscribe((state) => {
					if (state.olderBackends !== seeded)
						useBackendCompatibilityStore.setState({ olderBackends: seeded });
				})
			: undefined;
		if (seeded)
			useBackendCompatibilityStore.setState({ olderBackends: seeded });
		const hold = () => {
			dismissNotices();
			const chip = releaseChip();
			if (chip) openTooltip(chip);
		};
		for (const theme of THEMES) {
			const phase = `${stage}-${theme}`;
			let steady = 0;
			let last = {};
			let polls = 0;
			await waitFor(
				() => `${phase} did not hold: ${JSON.stringify(last)}`,
				() => {
					if (useStore.getState().uiPrefs?.theme !== theme)
						useStore.getState().setUiPrefs({ theme });
					if (!seeded && polls++ % 50 === 0) requestPass();
					hold();
					const older = useBackendCompatibilityStore.getState().olderBackends;
					const shown =
						document.documentElement.classList.contains("dark") ===
						(theme === "dark");
					const chip = releaseChip();
					const settled =
						older.length === expected &&
						(expected === 0 ? chip === null : tooltip() !== null);
					last = { shown, older: older.length, chip: chip !== null };
					steady = shown && settled ? steady + 1 : 0;
					return steady >= 10;
				},
			);
			await new Promise((done) =>
				requestAnimationFrame(() => requestAnimationFrame(done)),
			);
			const chip = releaseChip();
			report(phase, {
				dark: document.documentElement.classList.contains("dark"),
				appVersion,
				older: useBackendCompatibilityStore.getState().olderBackends,
				chip: chip
					? {
							tag: chip.tagName,
							label: chip.textContent,
							name: chip.getAttribute("aria-label"),
						}
					: null,
				tooltip: Array.from(
					tooltip()?.querySelectorAll("span > span") ?? [],
					(line) => line.textContent,
				),
			});
			await waitFor(
				`The client did not capture ${phase}`,
				async () => {
					hold();
					return (
						(await marker(`${home}/backend-release-captured-${phase}`)) !== null
					);
				},
				180_000,
			);
		}
		keepSeed?.();
	}
	report("done");
}

export async function runBackendReleaseChipProbe() {
	const proof = new URLSearchParams(location.search).get(
		"qaBackendReleaseChip",
	);
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`backend-release-chip-${phase}`, { proof, ...facts });
	try {
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
