// How each configured SSH backend stands, held by every other window (#1751).
// Only the main window watches the backends, while every window shows the
// title bar's notice and Settings → Backends.

import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendStatus,
	parseBackendStatuses,
} from "@/lib/platform/backendStatus";
import { createMainWindowMirror } from "@/lib/workspace/window/mainWindowMirror";

const setBackends = (backends: readonly BackendStatus[]) =>
	useBackendCompatibilityStore.setState({ backends });

export const backendStatusWindowMirror = createMainWindowMirror<
	readonly BackendStatus[]
>({
	event: "dure://backend/statuses",
	read: () => useBackendCompatibilityStore.getState().backends,
	subscribe: (onChange) =>
		useBackendCompatibilityStore.subscribe((state, previous) => {
			if (state.backends !== previous.backends) onChange();
		}),
	same: (left, right) => JSON.stringify(left) === JSON.stringify(right),
	vouches: (backends) => backends.length > 0,
	withdrawn: () => [],
	parse: parseBackendStatuses,
	hold: () => ({ apply: setBackends, releaseAll: () => setBackends([]) }),
});
