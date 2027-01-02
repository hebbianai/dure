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

const STARTER_BUILD_UUID_RE =
	/^[\dA-F]{8}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{12}$/;

function parseOptionalStarterBuild(value: unknown): string | null {
	return typeof value === "string" && STARTER_BUILD_UUID_RE.test(value)
		? value
		: null;
}

export interface MacosLocalNetworkStatus {
	readonly underStarter: boolean;
	readonly starterBuild: string | null;
}

export interface MacosLocalNetworkRequestResult {
	readonly underStarter: boolean;
	readonly sent: boolean;
	readonly starterBuild?: string | null;
}

function localRequester(): DureBackendRequester {
	return createDureBackendRequester({
		profileId: "local",
		invalidResponseCode: "response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "backend_transport_generation_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "backend_transport_request_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		"response_invalid",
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
	return {
		underStarter: result.underStarter,
		starterBuild: parseOptionalStarterBuild(result.starterBuild),
	};
}

/** Asks this Mac's local backend to send one Local Network mDNS packet when it
 * runs under Dure's verified session starter. Returns whether the backend runs
 * under the starter, whether the packet went out, and the active starter build
 * UUID when reported. */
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
		starterBuild: parseOptionalStarterBuild(result.starterBuild),
	};
}
