/**
 * The backend a CLI request goes to: a profile from this host's catalog, and
 * the SSH references this environment resolves for it. Commands that need a
 * backend take one of these, or resolve it here themselves.
 */
import { fileURLToPath } from "node:url";
import { APP_BACKEND_ID } from "./app-control-location.mjs";

const CLI_SCRIPT_PATH = fileURLToPath(new URL("../dure.mjs", import.meta.url));

/** The profile `--backend` names, or the one this environment selects. A
 * profile that can't be selected comes back as `{ error }`. */
export async function backendProfileQueryContext(opts) {
  try {
    const { selectBackendProfileForRequest } = await import("./local-backend.mjs");
    const { resolveBackendSshReferencesFromEnvironment } = await import("./backend-ssh-references.mjs");
    const selection = await selectBackendProfileForRequest({
      cliScriptPath: CLI_SCRIPT_PATH,
      explicitId: opts.backendSpecified ? opts.backend : undefined,
    });
    return {
      profile: selection.profile,
      transportOptions: {
        resolveSshReferences: (references) =>
          resolveBackendSshReferencesFromEnvironment(references),
      },
    };
  } catch (error) {
    return { error };
  }
}

/** The backend the app on this computer publishes to. */
export function appBackendContext() {
  return backendProfileQueryContext({ backendSpecified: true, backend: APP_BACKEND_ID });
}
