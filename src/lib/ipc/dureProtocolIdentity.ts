export {
	isDureDomainIdV1,
	isDureProviderConversationRefV1,
	isDureWireTokenV1,
	isDureBackendProfileIdV1,
	isDureSshHostIdV1,
} from "../../../cli/lib/contracts/protocol-identity.mjs";

/** This computer's own backend among the backend profiles, whose phones this
 * app's hub serves (`dure_phone_hub::host::LOCAL_PROFILE`). */
export const LOCAL_BACKEND_PROFILE = "local";
