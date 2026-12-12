import { t } from "@/lib/i18n";
import { readFile } from "@/lib/ipc/files";
import { useStore } from "@/store";

/** Steps an in-app probe takes around a capture, shared by the probes that
 * draw one surface in phases for a client to capture. */

export function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

export async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs = 30_000,
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 50));
	}
}

/** A fresh home raises first-run notices over the window; close them the
 * way a person would, leaving a dialog's own close button alone. */
export function dismissNotices() {
	const close = JSON.stringify(t("common.close"));
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label=${close}]`,
	)) {
		if (!button.closest('[role="dialog"]')) button.click();
	}
}

const painted = () =>
	new Promise((done) =>
		requestAnimationFrame(() => requestAnimationFrame(done)),
	);

/** The window shows `theme` and keeps it for half a second: the app may
 * still apply its saved appearance just after it starts. */
async function holdTheme(theme: "light" | "dark") {
	let steady = 0;
	await waitFor(`The ${theme} theme did not hold`, () => {
		if (useStore.getState().uiPrefs?.theme !== theme)
			useStore.getState().setUiPrefs({ theme });
		const shown =
			document.documentElement.classList.contains("dark") ===
			(theme === "dark");
		steady = shown ? steady + 1 : 0;
		return steady >= 10;
	});
}

/** The colour a token class resolves to on `surface`. */
export function tokenColor(surface: Element, className: string) {
	const sample = document.createElement("span");
	sample.className = className;
	surface.append(sample);
	const resolved = getComputedStyle(sample).color;
	sample.remove();
	return resolved;
}

/** Waits for the client's marker file `<home>/<name>`. Markers name the page
 * load, so a load that Vite's dependency optimizer replaced cannot answer for
 * the next. */
async function clientMarker(home: string, name: string) {
	const deadline = performance.now() + 480_000;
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

/** One state of the probed surface: how to show it and what to measure. */
interface ProbePhase {
	readonly name: string;
	readonly show: () => void | Promise<void>;
	readonly facts: () => object;
}

/** Reports `started` with this page load's id and waits for the client's
 * go, then shows each phase in light and then dark, reporting
 * `<phase>-<theme>` with its facts and waiting until the client captured it
 * (`scripts/qa/lib/probe-phase-capture.mjs`). */
export async function capturePhases(
	home: string,
	prefix: string,
	report: (phase: string, facts?: object) => void,
	phases: readonly ProbePhase[],
) {
	const run = crypto.randomUUID();
	report("started", { run });
	// The client starts once no newer load has replaced this one.
	await clientMarker(home, `${prefix}-go-${run}`);
	for (const theme of ["light", "dark"] as const) {
		for (const phase of phases) {
			const name = `${phase.name}-${theme}`;
			await phase.show();
			await holdTheme(theme);
			await painted();
			report(name, { run, ...phase.facts() });
			await clientMarker(home, `${prefix}-captured-${run}-${name}`);
		}
	}
	report("done");
}
