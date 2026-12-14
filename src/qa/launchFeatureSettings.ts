// Settings → General → Agent in the real app (#1901): Claude Code's
// experimental Code Mode switch, turned off and on through the real local
// backend, captured in light and dark. Then the client starts Claude agents
// to see what each launch carries (scripts/qa/launch-features-settings-client.mjs).

import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { qaLog } from "@/lib/qa/qaLog";
import { synchronizeProviderLaunchDefaults } from "@/lib/settings/providerLaunchDefaults";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import {
	capturePhases,
	check,
	dismissNotices,
	tokenColor,
	waitFor,
} from "@/qa/probeSteps";
import { useStore } from "@/store";

const PREFIX = "launch-features";
const FEATURE = "experimental_code_mode";

const title = () => t(`settings.general.launchFeature.${FEATURE}.title`);

function codeModeSwitch(): HTMLButtonElement | null {
	return document.querySelector<HTMLButtonElement>(
		`button[role="switch"][aria-label=${JSON.stringify(title())}]`,
	);
}

function permissionSwitch(): HTMLButtonElement | null {
	const label = t("settings.general.providerSkipPermissions", {
		label: "Claude Code",
	});
	return document.querySelector<HTMLButtonElement>(
		`button[role="switch"][aria-label=${JSON.stringify(label)}]`,
	);
}

function storedFeatures(): string[] {
	return (
		useStore.getState().providerLaunchDefaults?.defaults.claude?.features ?? []
	);
}

/** The row of `control`: the switch's SettingRow. */
function rowOf(control: Element): HTMLElement {
	const row = control.closest<HTMLElement>("div.flex.w-full");
	check(row, "The switch is not in a setting row");
	return row;
}

/** Shows the General page's Agent section with Code Mode `on`, set through
 * the switch as a person sets it, and read back from the backend. */
async function show(on: boolean) {
	dismissNotices();
	if (!codeModeSwitch()) openSettingsPage("general");
	await waitFor(
		"The Code Mode switch did not appear",
		() => Boolean(codeModeSwitch()),
		60_000,
	);
	const control = codeModeSwitch() as HTMLButtonElement;
	if ((control.getAttribute("aria-checked") === "true") !== on) control.click();
	await waitFor(
		"The switch did not settle",
		() =>
			codeModeSwitch()?.getAttribute("aria-checked") === String(on) &&
			!codeModeSwitch()?.disabled,
		60_000,
	);
	// What the backend has, not what the switch shows.
	await synchronizeProviderLaunchDefaults();
	check(
		storedFeatures().includes(FEATURE) === on,
		`The backend's launch defaults do not have Code Mode ${on ? "on" : "off"}`,
	);
	const permission = permissionSwitch();
	(permission ? rowOf(permission) : rowOf(control)).scrollIntoView({
		block: "center",
	});
	let last = "";
	let steady = 0;
	await waitFor("The Agent section kept changing", () => {
		dismissNotices();
		const text = rowOf(codeModeSwitch() as HTMLButtonElement).innerText;
		steady = text === last ? steady + 1 : 0;
		last = text;
		return steady >= 10;
	});
}

function facts() {
	const control = codeModeSwitch() as HTMLButtonElement;
	const row = rowOf(control);
	const permission = permissionSwitch();
	const titleOf = (element: HTMLElement) =>
		element.querySelector("span")?.getBoundingClientRect().left ?? null;
	return {
		dark: document.documentElement.classList.contains("dark"),
		checked: control.getAttribute("aria-checked") === "true",
		stored: storedFeatures(),
		readerVersion: useStore.getState().providerLaunchDefaultsReaderVersion,
		title: row.querySelector("span")?.textContent ?? "",
		desc: row.querySelector("p")?.textContent ?? "",
		labels: {
			title: title(),
			desc: t(`settings.general.launchFeature.${FEATURE}.desc`),
		},
		// The row lines up with the permission rows above it.
		titleLeft: titleOf(row),
		permissionTitleLeft: permission ? titleOf(rowOf(permission)) : null,
		descColor: getComputedStyle(row.querySelector("p") as Element).color,
		tokens: { muted: tokenColor(row, "text-muted-foreground") },
	};
}

async function clientMarker(home: string, name: string) {
	const deadline = performance.now() + 600_000;
	for (;;) {
		try {
			await readFile(`${home}/${name}`);
			return;
		} catch {
			check(performance.now() < deadline, `The client did not write ${name}`);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-launch-features.") && home.endsWith("/home"),
		"Launch feature QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	await capturePhases(home, PREFIX, report, [
		{ name: "off", show: () => show(false), facts },
		{ name: "on", show: () => show(true), facts },
	]);
	// Code Mode is on now. The client starts a Claude agent, then asks for it
	// off and starts another.
	report("launch-on", facts());
	await clientMarker(home, `${PREFIX}-turn-off`);
	await show(false);
	report("launch-off", facts());
}

export async function runLaunchFeatureSettingsProbe() {
	const proof = new URLSearchParams(location.search).get(
		"qaLaunchFeatureSettings",
	);
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`${PREFIX}-${phase}`, { proof, ...facts });
	try {
		await run(report);
	} catch (error) {
		report("failed", {
			message: error instanceof Error ? error.message : String(error),
		});
	}
}
