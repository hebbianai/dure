// Settings → Storage in the real app (#1235): for each scene the client set up
// (scripts/qa/storage-settings-client.mjs), show exactly its projects, open
// the Storage page, wait for the real inspection and report what each row,
// button and disk bar shows.

import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { qaLog } from "@/lib/qa/qaLog";
import { localRepositoryProjects } from "@/lib/scm/worktrees/worktreeReclaim";
import { getWorktreeReclaimState } from "@/lib/scm/worktrees/worktreeReclaimStore";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { capturePhases, check, tokenColor, waitFor } from "@/qa/probeSteps";
import { durableAppStorage, useStore } from "@/store";
import type { Project } from "@/types";

const PREFIX = "storage-settings";

interface Ready {
	scenes: Record<string, string[]>;
}

async function readReady(home: string): Promise<Ready> {
	const deadline = performance.now() + 900_000;
	for (;;) {
		try {
			const file = await readFile(`${home}/storage-settings-ready.json`);
			return JSON.parse(
				file.kind === "binary" ? atob(file.content) : file.content,
			);
		} catch {
			check(
				performance.now() < deadline,
				"The client did not set up the worktrees",
			);
			await new Promise((done) => setTimeout(done, 250));
		}
	}
}

/** Registers each path once as a local project and waits until the app
 *  knows it is a Git repository. */
async function registerProjects(paths: readonly string[]) {
	for (const path of paths) await useStore.getState().addLocalProject(path);
	const byPath = () =>
		new Map(
			localRepositoryProjects(useStore.getState().projects).map((project) => [
				project.path,
				project,
			]),
		);
	await waitFor("A fixture project is not a repository", () =>
		paths.every((path) => byPath().has(path)),
	);
	return byPath();
}

/** Shows exactly `projects`, durably, and holds them for ~800ms. */
async function showProjects(projects: readonly Project[]) {
	useStore.setState({ projects: [...projects] });
	await durableAppStorage.flush();
	const expected = projects.map((project) => project.path).join("\n");
	let steady = 0;
	await waitFor("The scene's projects did not hold", () => {
		const shown = localRepositoryProjects(useStore.getState().projects)
			.map((project) => project.path)
			.join("\n");
		steady = shown === expected ? steady + 1 : 0;
		return steady >= 16;
	});
}

function storageSection(): HTMLElement | null {
	const title = t("settings.storage.worktrees.title");
	for (const heading of document.querySelectorAll("section > div > p")) {
		if (heading.textContent === title) return heading.closest("section");
	}
	return null;
}

function scroller(element: HTMLElement): HTMLElement {
	const page = element.closest<HTMLElement>(
		'[data-slot="settings-dialog-scroll-page"]',
	);
	check(page, "The Storage page is not in the settings page scroller");
	return page;
}

function dismissNotices() {
	const close = JSON.stringify(t("common.close"));
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label=${close}]`,
	)) {
		// The settings dialog's own close stays.
		if (!button.closest('[role="dialog"]')) button.click();
	}
}

/** Opens the scene: its projects, the Storage page, a finished inspection
 *  of each and a page that stopped changing, scrolled to `at`. */
async function showScene(projects: readonly Project[], at: "top" | "end") {
	await showProjects(projects);
	if (!storageSection()) openSettingsPage("storage");
	await waitFor("The Storage page did not open", () =>
		Boolean(storageSection()),
	);
	await waitFor(
		"An inspection did not finish",
		() =>
			projects.every((project) => {
				const entry = getWorktreeReclaimState().projects[project.path];
				return entry?.status === "ready" && Boolean(entry.storage);
			}),
		180_000,
	);
	let last = "";
	let steady = 0;
	await waitFor("The Storage page kept changing", () => {
		dismissNotices();
		const text = storageSection()?.textContent ?? "";
		steady = text === last ? steady + 1 : 0;
		last = text;
		return steady >= 20;
	});
	const section = storageSection() as HTMLElement;
	const view = scroller(section);
	if (at === "end") view.scrollTop = view.scrollHeight;
	else section.scrollIntoView({ block: "start" });
}

function backgroundColor(surface: Element, className: string) {
	const sample = document.createElement("span");
	sample.className = className;
	surface.append(sample);
	const resolved = getComputedStyle(sample).backgroundColor;
	sample.remove();
	return resolved;
}

function sceneFacts() {
	const section = storageSection() as HTMLElement;
	const view = scroller(section);
	const frame = view.getBoundingClientRect();
	const inView = (element: Element) => {
		const rect = element.getBoundingClientRect();
		return rect.top >= frame.top - 0.5 && rect.bottom <= frame.bottom + 0.5;
	};
	const keptLabel = t("settings.storage.worktrees.keptDivider");
	const projects = Array.from(section.children)
		.slice(1)
		.map((block) => {
			const header = block.firstElementChild as HTMLElement;
			const [name, status] = Array.from(
				header.querySelectorAll("p"),
				(p) => p.textContent,
			);
			const actionButtons = Array.from(header.querySelectorAll("button")).filter(
				(candidate) => !candidate.hasAttribute("aria-label"),
			);
			const ignoredButton = actionButtons.find((candidate) =>
				candidate.textContent?.includes("with ignored"),
			);
			const button = actionButtons.find((candidate) => candidate !== ignoredButton);
			return {
				name,
				status,
				button: button?.textContent ?? null,
				ignoredButton: ignoredButton?.textContent ?? null,
				headerInView: inView(header),
				divider: Array.from(block.querySelectorAll("div")).some(
					(line) =>
						line.firstElementChild?.textContent === keptLabel &&
						line.lastElementChild?.getAttribute("aria-hidden") === "true",
				),
				lists: Array.from(block.querySelectorAll("ul"), (list) =>
					Array.from(list.children, (row) => {
						const [main, size, state] = Array.from(
							row.children,
						) as HTMLElement[];
						return {
							name: main.children[0]?.textContent ?? "",
							path: main.children[1]?.textContent ?? null,
							size: size.textContent,
							status: state.textContent,
							statusColor: getComputedStyle(state).color,
							statusClipped: state.scrollWidth > state.clientWidth + 0.5,
							inView: inView(row),
						};
					}),
				),
			};
		});
	return {
		dark: document.documentElement.classList.contains("dark"),
		intro: section.querySelector(":scope > div > p + p")?.textContent ?? null,
		labels: {
			intro: t("settings.storage.worktrees.desc"),
			none: t("settings.storage.worktrees.none"),
			mainCheckout: t("settings.storage.worktrees.mainCheckout"),
			merged: t("settings.storage.worktrees.reason.merged"),
			noSession: t("settings.storage.worktrees.reason.noSession"),
			inUse: t("settings.storage.worktrees.hold.inUse"),
			dirty: t("settings.storage.worktrees.hold.dirty"),
			locked: t("settings.storage.worktrees.hold.locked"),
			containsCheckout: t("settings.storage.worktrees.hold.containsCheckout"),
			ignoredFiles: t("settings.storage.worktrees.hold.ignoredFilesMore", {
				files: ".env, output/",
				count: 2,
			}),
			notCreated: t("settings.storage.worktrees.notCreated"),
		},
		tokens: {
			foreground: tokenColor(section, "text-foreground"),
			muted: tokenColor(section, "text-muted-foreground"),
			warnFill: backgroundColor(section, "bg-status-warn"),
			meterFill: backgroundColor(section, "bg-muted-foreground/50"),
		},
		meters: Array.from(section.querySelectorAll('[role="meter"]'), (meter) => ({
			label: meter.getAttribute("aria-label") ?? "",
			value: Number(meter.getAttribute("aria-valuenow")),
			fill: meter.firstElementChild
				? getComputedStyle(meter.firstElementChild).backgroundColor
				: null,
		})),
		scroll: {
			atEnd: view.scrollTop + view.clientHeight >= view.scrollHeight - 1,
		},
		projects,
	};
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-storage-settings.") && home.endsWith("/home"),
		"Storage QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	const { scenes } = await readReady(home);
	const projects = await registerProjects([
		...new Set(Object.values(scenes).flat()),
	]);
	await capturePhases(
		home,
		PREFIX,
		report,
		Object.entries(scenes).map(([name, paths]) => ({
			name,
			show: () =>
				showScene(
					paths.map((path) => projects.get(path) as Project),
					name.endsWith("-end") ? "end" : "top",
				),
			facts: sceneFacts,
		})),
	);
}

export async function runStorageSettingsProbe() {
	const proof = new URLSearchParams(location.search).get("qaStorageSettings");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`${PREFIX}-${phase}`, { proof, ...facts });
	try {
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
