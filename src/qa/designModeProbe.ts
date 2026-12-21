/**
 * Design Mode live probe: verifies that the remote-page bridge frame inside
 * Tauri can reach IPC by listening for the injected script's initial capture
 * event. Triggered by `echo "designmode:http://localhost:1443" > qa.autorun`.
 */

import { openDesignModeBrowser } from "@/lib/design/designModeBrowser";
import { subscribeDesignModeCaptures } from "@/lib/design/designModeCaptureEvents";
import { asParsedQaFlag, type ParsedQaFlag } from "@/lib/qa/qaFlag";
import { qaLog } from "@/lib/qa/qaLog";

/** Extract the target URL from a parsed `designmode:<url>` flag directive. */
export function designModeProbeUrl(
	flag: ParsedQaFlag | string,
): string | undefined {
	return asParsedQaFlag(flag).directives.get("designmode");
}

export async function runDesignModeProbe(
	flag: ParsedQaFlag | string,
): Promise<void> {
	const url = designModeProbeUrl(flag) ?? "http://localhost:1443";
	qaLog("designmode", { phase: "start", url });
	subscribeDesignModeCaptures();
	const seen: unknown[] = [];
	const stop = await import("@tauri-apps/api/event").then(({ listen }) =>
		listen("dure://design-mode/capture", (event) => {
			seen.push(event.payload);
			qaLog("designmode", { phase: "capture", payload: event.payload });
		}),
	);
	try {
		const opened = await openDesignModeBrowser(url, "button.save");
		qaLog("designmode", { phase: "opened", ...opened });
	} catch (error) {
		qaLog("designmode", { phase: "open_failed", error: String(error) });
		stop();
		return;
	}
	await new Promise((resolve) => setTimeout(resolve, 6000));
	qaLog("designmode", {
		phase: "done",
		received: seen.length,
		ipcReachedFromRemotePage: seen.length > 0,
	});
	stop();
}
