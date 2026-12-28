// Settings → Storage (#4806) over the canned backend of `pnpm ui:capture`.
// `?scene=` picks `<state>-<lang>` where state is `rows`, `confirm-one`,
// `confirm-many`, or `result`, and lang is `en`, `ko`, or `fr`.

import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { ProjectStorageSection } from "@/components/settings/ProjectStorageSection";
import { ensureLangLoaded, type Lang, setLang, t } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { useStore } from "@/store";
import "@/index.css";

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;
const REPO = "/work/dure";

const rawScene = new URLSearchParams(location.search).get("scene") ?? "rows-en";
const match = rawScene.match(
	/^(rows|confirm-one|confirm-many|result|auto-remove-offer|auto-remove-on)-(en|ko|fr)$/u,
);
const mode = (match?.[1] ?? "rows") as
	| "rows"
	| "confirm-one"
	| "confirm-many"
	| "result"
	| "auto-remove-offer"
	| "auto-remove-on";
const lang = (match?.[2] ?? "en") as Lang;

await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

useStore.setState({
	projects: [
		{ id: "dure", name: "dure", path: REPO, kind: "local", isRepo: true },
	],
});

function instance(name: string, index: number) {
	return {
		schemaVersion: 1 as const,
		canonicalPath: `${REPO}/.worktrees/${name}`,
		gitCommonDir: `${REPO}/.git`,
		gitDir: `${REPO}/.git/worktrees/${name}`,
		instanceToken: `dwt1_${String(index).padStart(32, "a")}`,
	};
}

function digest(seed: number): string {
	return String(seed).padStart(64, "b");
}

function ignoredEntry(
	name: string,
	index: number,
	sizeBytes: number,
	entries: string[],
	more: number,
) {
	return {
		path: `${REPO}/.worktrees/${name}`,
		branch: `agent/${name}`,
		main: false,
		buildOutputBytes: 0,
		reclaim: {
			instance: instance(name, index),
			branch: `agent/${name}`,
			hold: "ignored_files",
			sizeBytes,
			ignoredFiles: { entries, more, digest: digest(index) },
		},
		reclaimReason: null,
	};
}

const BASE_CHECKOUTS = [
	{
		path: REPO,
		branch: "main",
		main: true,
		buildOutputBytes: 6 * GIB,
		reclaim: null,
		reclaimReason: null,
	},
	{
		path: `${REPO}/.worktrees/feedback-1210`,
		branch: "agent/feedback-1210",
		main: false,
		buildOutputBytes: 18 * GIB,
		reclaim: {
			instance: instance("feedback-1210", 1),
			branch: "agent/feedback-1210",
			hold: null,
			sizeBytes: 18 * GIB,
		},
		reclaimReason: "merged",
	},
	{
		path: `${REPO}/.worktrees/roadmap-1189`,
		branch: "agent/roadmap-1189",
		main: false,
		buildOutputBytes: 4608 * MIB,
		reclaim: {
			instance: instance("roadmap-1189", 2),
			branch: "agent/roadmap-1189",
			hold: null,
			sizeBytes: 4608 * MIB,
		},
		reclaimReason: "no_session",
	},
	{
		path: `${REPO}/.worktrees/roadmap-1238`,
		branch: "agent/roadmap-1238",
		main: false,
		buildOutputBytes: 12 * GIB,
		reclaim: {
			instance: instance("roadmap-1238", 3),
			branch: "agent/roadmap-1238",
			hold: "in_use",
			sizeBytes: null,
		},
		reclaimReason: null,
	},
	{
		path: `${REPO}/.worktrees/roadmap-1176`,
		branch: "agent/roadmap-1176",
		main: false,
		buildOutputBytes: 2 * GIB,
		reclaim: {
			instance: instance("roadmap-1176", 4),
			branch: "agent/roadmap-1176",
			hold: "dirty",
			sizeBytes: null,
		},
		reclaimReason: null,
	},
	{
		path: `${REPO}/.worktrees/cleanup-889`,
		branch: "agent/cleanup-889",
		main: false,
		buildOutputBytes: 1 * GIB,
		reclaim: {
			instance: instance("cleanup-889", 5),
			branch: "agent/cleanup-889",
			hold: "locked",
			sizeBytes: null,
		},
		reclaimReason: null,
	},
	{
		path: `${REPO}/.worktrees/by-hand`,
		branch: "by-hand",
		main: false,
		buildOutputBytes: 800 * MIB,
		reclaim: null,
		reclaimReason: null,
	},
];

const ONE_IGNORED = ignoredEntry(
	"qa-traces",
	10,
	3584 * MIB,
	[".env", "output/"],
	2,
);

const SECOND_IGNORED = ignoredEntry(
	"local-env",
	11,
	420 * MIB,
	[".env"],
	0,
);

const MANY_IGNORED = [
	ONE_IGNORED,
	ignoredEntry(
		"playwright-shots",
		12,
		1228 * MIB,
		["playwright-report-2026-12-28.html", "local-settings.json"],
		4,
	),
	ignoredEntry("oauth-debug", 13, 640 * MIB, [".env.local", "oauth-dump.log"], 1),
	ignoredEntry("mobile-notes", 14, 510 * MIB, ["screenshots/", "device.log"], 0),
	ignoredEntry("perf-trace", 15, 390 * MIB, ["trace-cpu.json", "heap.snapshot"], 3),
	ignoredEntry("seed-db", 16, 280 * MIB, ["local.sqlite", ".env"], 0),
	ignoredEntry("bench-run", 17, 190 * MIB, ["bench-results.csv"], 0),
];

function storageSnapshot(checkouts: unknown[]) {
	return {
		repositoryPath: REPO,
		volume: { id: "disk-1", freeBytes: 84 * GIB, totalBytes: 500 * GIB },
		checkouts,
	};
}

let inspectCount = 0;

const bridge = (
	window as unknown as {
		__TAURI_INTERNALS__: {
			invoke: (cmd: string, args?: unknown) => Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);

bridge.invoke = (cmd, args) => {
	if (cmd === "read_worktree_auto_remove") {
		if (mode === "auto-remove-offer") {
			return Promise.resolve({
				[REPO]: { enabled: false, offerDismissed: false },
			});
		}
		if (mode === "auto-remove-on") {
			return Promise.resolve({
				[REPO]: {
					enabled: true,
					offerDismissed: true,
					lastRemoved: {
						removedCount: 6,
						freedBytes: 960 * MIB,
						removedAtMs: Date.now() - 2 * 60 * 60 * 1000,
					},
				},
			});
		}
		return Promise.resolve({
			[REPO]: { enabled: false, offerDismissed: true },
		});
	}
	if (cmd === "inspect_checkout_storage") {
		inspectCount += 1;
		if (mode === "confirm-many") {
			return Promise.resolve(storageSnapshot([...BASE_CHECKOUTS, ...MANY_IGNORED]));
		}
		if (mode === "result") {
			if (inspectCount === 1) {
				return Promise.resolve(
					storageSnapshot([...BASE_CHECKOUTS, ONE_IGNORED, SECOND_IGNORED]),
				);
			}
			// After removal: qa-traces went, local-env stayed because .env.local appeared.
			return Promise.resolve(
				storageSnapshot([
					...BASE_CHECKOUTS,
					ignoredEntry("local-env", 11, 420 * MIB, [".env", ".env.local"], 1),
				]),
			);
		}
		return Promise.resolve(storageSnapshot([...BASE_CHECKOUTS, ONE_IGNORED]));
	}
	if (cmd === "reclaim_worktrees") {
		return Promise.resolve([
			{ outcome: "removed", freedBytes: 3584 * MIB },
			{
				outcome: "kept",
				hold: "ignored_files",
				ignoredFiles: {
					entries: [".env", ".env.local"],
					more: 1,
					digest: digest(99),
				},
			},
		]);
	}
	return canned(cmd, args);
};

function Scene() {
	useEffect(() => {
		if (
			mode === "rows" ||
			mode === "auto-remove-offer" ||
			mode === "auto-remove-on"
		) {
			return;
		}
		let confirmed = false;
		const timer = setInterval(() => {
			const buttons = [...document.querySelectorAll("button")];
			const ignoredButton = buttons.find((button) => {
				const text = button.textContent ?? "";
				return (
					text.includes("with ignored files") ||
					text.includes("무시된 파일까지") ||
					text.includes("avec fichiers ignorés")
				);
			});
			if (!confirmed && ignoredButton && !ignoredButton.disabled) {
				ignoredButton.click();
				confirmed = true;
				if (mode !== "result") clearInterval(timer);
				return;
			}
			if (confirmed && mode === "result") {
				const removeButton = buttons.find(
					(button) =>
						button.textContent === t("settings.storage.worktrees.remove"),
				);
				if (removeButton && !removeButton.disabled) {
					removeButton.click();
					clearInterval(timer);
				}
			}
		}, 20);
		return () => clearInterval(timer);
	}, []);

	return (
		<div className="mx-auto max-w-[700px] px-6 py-4">
			<ProjectStorageSection />
		</div>
	);
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<Scene />);
