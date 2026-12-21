import { requestPastAdmission } from "./backend-admission.mjs";
import {
  loadBackendProfiles,
  selectBackendProfile,
} from "./backend-profiles.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";

const PREFIX = "backend-profile:";

function isBackendProfileEndpoint(endpoint) {
  return typeof endpoint === "string" && endpoint.startsWith(PREFIX);
}

function selectedProfile(endpoint, environment) {
  const explicitId = endpoint.slice(PREFIX.length) || undefined;
  return selectBackendProfile(loadBackendProfiles({ environment }), {
    explicitId,
    environment,
  }).profile;
}

/** Whether the backend profile an orchestration endpoint names advertises
 * `capability`. Any other endpoint, or a catalog that cannot be read, is not
 * known to; a request to it reports why it cannot be reached. */
export function orchestrationEndpointAdvertises(endpoint, capability, environment = process.env) {
  if (!isBackendProfileEndpoint(endpoint)) return false;
  try {
    return selectedProfile(endpoint, environment).expected.capabilities.includes(capability);
  } catch {
    return false;
  }
}

/** The receipt of one orchestration request through the backend profile
 * `endpoint` names. A request the backend refuses at admission ran nothing,
 * so it is sent again for a few seconds, reads and changes alike: an inbox
 * read or a report then gets past a busy backend. */
export async function requestOrchestrationThroughBackendProfile(
  endpoint,
  request,
  {
    environment = process.env,
    performRequest = performBackendProfileRequest,
    pause,
    signal,
  } = {},
) {
  if (!isBackendProfileEndpoint(endpoint)) {
    throw new Error("orchestration backend profile endpoint is invalid");
  }
  const profile = selectedProfile(endpoint, environment);
  const response = await requestPastAdmission(() => performRequest(
    profile,
    {
      operation: "orchestration.invoke",
      body: request,
      requiredCapabilities: ["orchestration.invoke",
        ...(["dispatch.deadline.set", "dispatch.deadline.get"].includes(request.method) ? ["orchestration.dispatch.deadline_v1"] : []),
        ...(request.method === "interaction.progress" ? ["orchestration.interaction.progress_v1"] : []),
      ],
    },
    {
      maxResponseBytes: 2 * 1024 * 1024,
      resolveSshReferences: (references) =>
        resolveBackendSshReferencesFromEnvironment(references, environment),
      signal,
    },
  ), { pause });
  return response.result;
}
