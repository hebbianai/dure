import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { qaLog } from "@/lib/qa/qaLog";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { useStore } from "@/store";

/** Inside the real App: how the title bar and Settings → Backends show the
 * configured SSH backends (#1136, #1751). The client writes the disposable
 * catalog between stages. Stages:
 *
 * - `empty`: no SSH backend. No notice, and Settings has no Backends page.
 * - `unreachable`: SSH profiles pinned to a closed port, read through the
 *   real transport and the app's profile facts. Each can't be reached and
 *   none raises the notice, although one lacks a capability.
 * - `few` and `many`: statuses seeded into the store, as no released
 *   backend can be outdated or behind this build on demand.
 *
 * Each stage is shown in light and dark, with the title bar's notice open,
 * then with Settings open on Backends. */
type Stage = "empty" | "unreachable" | "few" | "many";
type View = "titlebar" | "settings";

const STAGES: readonly Stage[] = ["empty", "unreachable", "few", "many"];
const THEMES = ["light", "dark"] as const;
const VIEWS: readonly View[] = ["titlebar", "settings"];
/** The SSH profiles the client pins for `unreachable`, in catalog order. */
const UNREACHABLE = ["build-vm", "gpu-box"];

/** A backend status's profile, its remote and where its profile points. */
function sshBackend(profileId: string, host: string, port = 22) {
	const remote = { host, port, user: "dure" };
	return {
		profileId,
		remote,
		profile: { target: { source: "ssh" as const, hostId: profileId, remote } },
	};
}

function seeded(stage: Stage, appVersion: string): BackendStatus[] | null {
	const few: BackendStatus[] = [
		{
			...sshBackend("build-vm", "build-vm.internal"),
			kind: "outdated",
			reason: "features",
			version: "0.2.90",
		},
		{
			...sshBackend("gpu-box", "10.0.4.12", 2222),
			kind: "behind",
			version: "0.2.110",
		},
	];
	if (stage === "few") return few;
	if (stage !== "many") return null;
	return [
		...few,
		{
			...sshBackend("old-box", "old-box.lan"),
			kind: "outdated",
			reason: "fix",
			version: "0.2.94",
		},
		{
			...sshBackend("staging", "staging.internal"),
			kind: "unreachable",
		},
		{
			...sshBackend("ci-runner", "ci.internal"),
			kind: "current",
			version: appVersion,
		},
		{
			...sshBackend("lab-mac", "lab-mac.local"),
			kind: "behind",
			version: "0.2.116",
		},
	];
}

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
const settingsDialog = () =>
	document.querySelector<HTMLElement>(
		'[data-slot="settings-dialog-scroll-page"]',
	);
const backendRows = () =>
	Array.from(document.querySelectorAll<HTMLElement>("[data-backend-row]"));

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

function closeSettings() {
	settingsDialog()
		?.closest('[role="dialog"]')
		?.dispatchEvent(
			new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
		);
}

/** Ask the app's watch for a pass now instead of at its next minute. */
const requestPass = () => document.dispatchEvent(new Event("visibilitychange"));

function facts(view: View) {
	const chip = releaseChip();
	return {
		dark: document.documentElement.classList.contains("dark"),
		backends: useBackendCompatibilityStore.getState().backends,
		chip: chip
			? {
					tag: chip.tagName,
					label: chip.textContent,
					name: chip.getAttribute("aria-label"),
				}
			: null,
		tooltip:
			view === "titlebar"
				? Array.from(
						tooltip()?.querySelectorAll("span > span") ?? [],
						(line) => line.textContent,
					)
				: [],
		backendsInNavigation:
			document.getElementById("settings-nav-backends") !== null,
		rows: backendRows().map((row) => ({
			profileId: row.dataset.backendRow,
			status: row.querySelector('[role="status"]')?.textContent,
			text: row.textContent,
		})),
	};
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
	report("started", { appVersion });

	for (const stage of STAGES) {
		await waitFor(
			`The client did not prepare ${stage}`,
			async () => (await marker(`${home}/backend-release-stage`)) === stage,
			300_000,
		);
		const seed = seeded(stage, appVersion);
		const expected =
			seed?.length ?? (stage === "unreachable" ? UNREACHABLE.length : 0);
		// The app's own pass would replace the seed; put it back before React
		// renders the replacement.
		const keepSeed = seed
			? useBackendCompatibilityStore.subscribe((state) => {
					if (state.backends !== seed)
						useBackendCompatibilityStore.setState({ backends: seed });
				})
			: undefined;
		if (seed) useBackendCompatibilityStore.setState({ backends: seed });
		const profiles =
			stage === "unreachable" ? await listDureBackendProfiles() : [];
		for (const theme of THEMES) {
			for (const view of VIEWS) {
				const phase = `${stage}-${theme}-${view}`;
				let steady = 0;
				let last = {};
				let polls = 0;
				await waitFor(
					() => `${phase} did not hold: ${JSON.stringify(last)}`,
					() => {
						if (useStore.getState().uiPrefs?.theme !== theme)
							useStore.getState().setUiPrefs({ theme });
						if (!seed && polls++ % 50 === 0) requestPass();
						dismissNotices();
						const backends = useBackendCompatibilityStore.getState().backends;
						const listed =
							backends.length === expected &&
							(stage !== "unreachable" ||
								backends.every((backend) => backend.kind === "unreachable"));
						const chip = releaseChip();
						if (view === "titlebar") {
							if (settingsDialog()) closeSettings();
							if (chip) openTooltip(chip);
						} else if (!settingsDialog()) {
							openSettingsPage("backends");
						}
						const shown =
							document.documentElement.classList.contains("dark") ===
							(theme === "dark");
						const settled =
							view === "titlebar"
								? !settingsDialog() && (chip === null || tooltip() !== null)
								: settingsDialog() !== null &&
									backendRows().length === expected;
						last = { shown, listed, settled, backends: backends.length };
						steady = shown && listed && settled ? steady + 1 : 0;
						return steady >= 10;
					},
				);
				await new Promise((done) =>
					requestAnimationFrame(() => requestAnimationFrame(done)),
				);
				report(phase, {
					appVersion,
					...facts(view),
					...(stage === "unreachable" ? { profiles } : {}),
				});
				await waitFor(
					`The client did not capture ${phase}`,
					async () => {
						dismissNotices();
						return (
							(await marker(`${home}/backend-release-captured-${phase}`)) !==
							null
						);
					},
					180_000,
				);
			}
		}
		closeSettings();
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
