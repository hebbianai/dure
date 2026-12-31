import { BACKEND_WAIT_MS, backendRequestWait } from "@/lib/ipc/dureBackend";
import { onLocalBackendUp, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { providerCheckIncomplete } from "../../../cli/lib/contracts/launch-provider.mjs";

/** Only the read-only preview has this cadence. Send owns its own deadline. */
function waitForPreview(signal: AbortSignal, local: boolean) {
	return new Promise<void>((resolve) => {
		const timer = setTimeout(done, 1000);
		const unsubscribe = local ? onLocalBackendUp(done) : undefined;
		signal.addEventListener("abort", done, { once: true });
		function done() {
			clearTimeout(timer);
			unsubscribe?.();
			signal.removeEventListener("abort", done);
			resolve();
		}
	});
}

/** Only an explicit checking reply proves the host is still answering.
 * A usable partial can request one follow-up, never a series of them. */
export async function readProviderPreview(
	signal: AbortSignal,
	local: boolean,
	read: () => Promise<"partial" | undefined>,
	failed: (error: unknown) => void,
) {
	let silentSince = Date.now();
	let partial = false;
	while (!signal.aborted) {
		try {
			const result = await read();
			if (signal.aborted || partial || result !== "partial") return;
			partial = true;
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof Error && "code" in error ? error.code : undefined;
			const checking = providerCheckIncomplete(code);
			const wait = backendRequestWait(code);
			if (partial && (checking || wait)) return;
			const { start, updatingData } = usePreviousBackendStore.getState().shown;
			const startup = local && (start === "starting" || updatingData) && wait === "unreachable";
			if (checking) silentSince = Date.now();
			else if ((!startup && wait !== "waiting") || Date.now() - silentSince >= BACKEND_WAIT_MS) {
				failed(error);
				return;
			}
		}
		await waitForPreview(signal, local);
	}
}
