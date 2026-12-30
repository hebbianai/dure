// Local-only macOS Local Network backend requests (#4060 Slice 3):
// when Dure's local backend runs under the pre-signed session starter, the
// backend itself sends the single mDNS packet that raises macOS's Local
// Network prompt for the starter.
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendRequestError,
	type DureBackendRequester,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";

interface MacosLocalNetworkStatus {
	readonly underStarter: boolean;
}

export interface MacosLocalNetworkRequestResult {
	readonly underStarter: boolean;
	readonly sent: boolean;
}

function localRequester(): DureBackendRequester {
	return createDureBackendRequester({
		profileId: "local",
		invalidResponseCode: "macos_local_network_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "macos_local_network_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "macos_local_network_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		"macos_local_network_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

/** Whether this Mac's local backend currently runs under Dure's verified
 * pre-signed session starter. Read-only; sends no network packet. */
export async function macosLocalNetworkStatus(
	request: DureBackendRequester = localRequester(),
): Promise<MacosLocalNetworkStatus> {
	const response = await request("macos_local_network.status", {
		schemaVersion: 1,
	});
	const result = asRecord(response.result);
	if (
		result?.schemaVersion !== 1 ||
		typeof result.underStarter !== "boolean"
	) {
		throw invalidResponse();
	}
	return { underStarter: result.underStarter };
}

/** Asks this Mac's local backend to send one Local Network mDNS packet when it
 * runs under Dure's verified session starter. Returns whether the backend runs
 * under the starter and whether the packet went out. */
export async function requestMacosLocalNetwork(
	request: DureBackendRequester = localRequester(),
): Promise<MacosLocalNetworkRequestResult> {
	const response = await request("macos_local_network.request", {
		schemaVersion: 1,
	});
	const result = asRecord(response.result);
	if (
		result?.schemaVersion !== 1 ||
		typeof result.underStarter !== "boolean" ||
		typeof result.sent !== "boolean"
	) {
		throw invalidResponse();
	}
	return {
		underStarter: result.underStarter,
		sent: result.sent,
	};
}
