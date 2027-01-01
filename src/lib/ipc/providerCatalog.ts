import {
	type ObservedProviderCatalogV1,
	parseProviderCatalog,
} from "@/lib/agents/providerModels";
import { createDureBackendRequester } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

export type ProviderCatalogRequest = {
	providerId: string;
	credentialProfile?: { referenceId: string; profileDirectoryName: string };
} & ({ profileId: string } | { authority: DureBackendRouteAuthorityV1 });

export async function readProviderCatalog(
	request: ProviderCatalogRequest,
): Promise<ObservedProviderCatalogV1> {
	const authority = "authority" in request ? request.authority : undefined;
	const backend = createDureBackendRequester({
		profileId: "profileId" in request ? request.profileId : undefined,
		invalidResponseCode: "provider_catalog_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "provider_catalog_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "provider_catalog_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const response = await backend(
		"provider_catalog.read",
		{
			schemaVersion: 1,
			providerId: request.providerId,
			credentialProfile: request.credentialProfile ?? null,
		},
		authority ? { kind: "exact", authority } : { kind: "complete_selected_snapshot" },
	);
	const catalog = parseProviderCatalog(response.result);
	if (!catalog) throw new Error("provider_catalog_response_invalid");
	return catalog;
}
