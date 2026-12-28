import { invoke } from "@tauri-apps/api/core";

import type { DictationDiagnostics } from "../../../cli/lib/contracts/dictation-diagnostics.mjs";

export type { DictationDiagnostics } from "../../../cli/lib/contracts/dictation-diagnostics.mjs";

export const readDictationDiagnostics = (): Promise<DictationDiagnostics> =>
	invoke<DictationDiagnostics>("read_dictation_diagnostics").catch(() => ({
		schemaVersion: 1,
		state: "unavailable",
		events: [],
	}));
