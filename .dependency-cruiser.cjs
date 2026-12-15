// SPDX-License-Identifier: Apache-2.0

// Dependency boundary gate (dependency-cruiser), introduced with the
// 2026-08-01 folder cleanup.
//
// The architecture-fitness gate ratchets quantities (god-file lines, direct
// invoke sites per file, flat root files); this config freezes directions
// (which modules may depend on which, and no new violators). Run it with
// pnpm depcruise (part of verify:frontend). Exception lists may only shrink.

/** Files that still import @tauri-apps/api/core outside src/lib/ipc/ are the
 *  architecture-fitness gate's directTauriInvoke debt. That gate fails on an
 *  allowance the code no longer uses, so this list stays exactly the files
 *  that still need it, and any other file importing the module is an error. */
const DIRECT_TAURI_CORE_DEBT = Object.keys(
	require("./scripts/architecture-fitness-baseline.json").directTauriInvoke,
).map((filename) => `^${filename.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`);

module.exports = {
	options: {
		doNotFollow: { path: "node_modules" },
		tsPreCompilationDeps: true,
		tsConfig: { fileName: "tsconfig.json" },
	},
	forbidden: [
		{
			name: "invoke-outside-ipc",
			comment:
				"src/lib/ipc/ owns the invoke wrappers; a new file must not import @tauri-apps/api/core directly",
			severity: "error",
			from: { pathNot: ["^src/lib/ipc(\\.|/)"].concat(DIRECT_TAURI_CORE_DEBT) },
			to: { path: "@tauri-apps/api/core" },
		},
		{
			name: "lib-to-components",
			comment: "logic (lib) never depends on the surface (components)",
			severity: "error",
			from: { path: "^src/lib" },
			to: { path: "^src/components" },
		},
		{
			name: "terminal-protocol-isolation",
			comment:
				"The terminal wire protocol depends only on its own modules and generated contracts, never client state or presentation.",
			severity: "error",
			from: { path: "^src/lib/terminal/protocol/" },
			to: {
				path: ["^src/", "(^|/)(react|react-dom|zustand|@tauri-apps)(/|$)"],
				pathNot: ["^src/lib/terminal/protocol/", "^src/contracts/"],
			},
		},
		{
			name: "source-does-not-import-xterm",
			comment:
				"application and QA source render Host-projected frames and never import the retired browser parser",
			severity: "error",
			from: { path: "^src/" },
			to: { path: "^node_modules/\\.pnpm/@xterm" },
		},
		{
			name: "terminal-pane-entrypoints-have-no-xterm-closure",
			comment:
				"every product pane entrypoint must remain transitively independent of the retired browser parser",
			severity: "error",
			from: {
				path: [
					"^src/components/terminal/TerminalView\\.tsx$",
					"^src/components/panels/(NativeAgentPanel|TerminalPanel)\\.tsx$",
					"^src/components/workspace/AgentSessionWindow\\.tsx$",
				],
			},
			to: { path: "^node_modules/\\.pnpm/@xterm", reachable: true },
		},
		{
			name: "no-circular",
			comment:
				"no circular dependencies: when the rule came in on 2026-08-01, five type-leaf extractions removed all 40 (40→25→0) and it became an error. A new cycle fails the gate at once.",
			severity: "error",
			from: {},
			to: { circular: true },
		},
		{
			// Tier 0: ui/ primitives are domain-free. They may depend on lib
			// (theme/util helpers) but never on domain clusters, the shared
			// composite tier, or the store.
			name: "ui-tier-purity",
			comment:
				"UI primitives cannot import domain/common components or the store",
			severity: "error",
			from: { path: "^src/components/ui/" },
			to: {
				path: "^src/(store|components/(?!ui/))",
			},
		},
		{
			// Tier 1: common/ composites are reusable across domains. They build
			// on ui/ and lib but must not import domain clusters or the store —
			// domain meaning stays at the call site.
			name: "common-tier-purity",
			comment:
				"common/ composites build only on ui and lib; they must not import domain clusters or the store",
			severity: "error",
			from: { path: "^src/components/common/" },
			to: {
				path: "^src/(store|components/(?!(ui|common)/))",
			},
		},
	],
};
