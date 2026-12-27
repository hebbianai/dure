import type {
	BackendStart,
	PreviousBackend,
	PreviousBackendEnd,
	ShownPreviousBackend,
} from "@/lib/ipc/durePreviousBackend";

const UNDER_WAY: readonly (PreviousBackendEnd | null)[] = [
	"asking",
	"ending",
	"starting",
	"answered",
];

/** An older backend that hung in the way of this computer's own, with
 * `backend` changed, as the native app tells every window. */
export function previousBackendFixture(
	backend: Partial<PreviousBackend> | null = {},
	end: PreviousBackendEnd | null = null,
	startingCurrent = false,
	updatingData = false,
	start: BackendStart | null = null,
): ShownPreviousBackend {
	return {
		appVersion: "0.2.144",
		backend: backend && {
			state: "hung",
			release: "0.2.140",
			processId: 4242,
			startedAtMs: 1_765_670_400_000,
			executable:
				"/Users/someone/.dure/versions/0.2.140/bin/dure-control-plane",
			checks: [{ check: "lock", ok: true, recorded: null, found: null }],
			process: "macos-proc-unique-v3:42:1765670400:12",
			beingEnded: false,
			...backend,
		},
		end,
		underWay:
			UNDER_WAY.includes(end) || (end === null && backend?.beingEnded === true),
		startingCurrent,
		updatingData,
		start,
	};
}
