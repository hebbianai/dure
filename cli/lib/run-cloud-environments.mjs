import { performBackendProfileRequest } from "./backend-transport.mjs";
import { validCloudEnvironment } from "./contracts/agent-spawn-worktree.mjs";
import { CLOUD_ENVIRONMENTS, cloudChoices } from "./contracts/cloud-environments.mjs";
import { startPlace } from "./agent-start-query.mjs";
import { wholeProjectId } from "./project-selector.mjs";

const setup = "Create and publish an environment in Codex Settings > Codex Cloud > Environments.";
const accountHint = "Choose a registered login with --account to list its environments.";
const unavailable = "Could not list saved environments. Use the complete published environment ID or --env default.";

async function read({ backend, executionProfile, requestBackend = performBackendProfileRequest, ...project }) {
  if (executionProfile?.kind !== "credential_reference") return { hint: accountHint };
  if (!backend?.profile?.expected?.capabilities?.includes(CLOUD_ENVIRONMENTS)) {
    return { hint: "Update the backend to list saved environments." };
  }
  try {
    const { result } = await requestBackend(backend.profile, {
      operation: "agent_spawn.cloud_environments", requiredCapabilities: [CLOUD_ENVIRONMENTS],
      body: { schemaVersion: 1, providerId: "codex", referenceId: executionProfile.reference_id,
        credentialGeneration: executionProfile.credential_generation, place: startPlace(project) },
    }, backend.transportOptions);
    const choices = cloudChoices("codex", result);
    return { ...choices, hint: choices.catalog ? undefined : unavailable };
  } catch {
    return { hint: unavailable };
  }
}

/** Only an opaque ID can reach preview. Resolve a name once, before either
 * phase of the Run, so a catalog change cannot retarget the apply. */
export async function selectCloudEnvironment(selection, context) {
  if (selection === "default") return {};
  if (validCloudEnvironment("codex", selection)) return { environmentId: selection };
  const { catalog, lastUsed, hint } = await read(context);
  if (selection === undefined) return lastUsed ? { environmentId: lastUsed } : {};
  if (!catalog) return { error: hint };
  const matches = catalog.filter(({ name }) => name === selection);
  if (matches.length !== 1) return { error: matches.length
    ? "Several environments share that name. Pass the complete published environment ID to --env."
    : "No published environment has that name on this account. Check dure run --cloud --list-environments." };
  return { environmentId: matches[0].id };
}

/** Listing has no prompt, parent, retry key, presentation or launch. */
export async function listCloudEnvironments(opts, { providerId, descriptor, backend, projectPath, resolveAppBackend }) {
  let environments = [];
  let hint = "Set up a cloud environment in Claude Code on the web at https://claude.ai/code.";
  if (providerId === "codex") {
    const { resolveAgentRunAccount } = await import("./agent-run.mjs");
    const executionProfile = await resolveAgentRunAccount({ providerId, descriptor, backend, resolveAppBackend,
      backendProfileId: backend.profile?.id ?? "local", account: opts.account });
    const project = await wholeProjectId(opts.project || undefined, { backend });
    if (project.error) throw Object.assign(new Error(project.error.message), project.error);
    const choices = await read({ backend, executionProfile, projectId: project.projectId, projectPath,
      implicitProject: !opts.projectSpecified && !opts.pathSpecified });
    environments = [
      { name: "Default", selected: !choices.lastUsed, default: true },
      ...(choices.catalog ?? []).map(({ name, shared, id }) => ({ name, shared, selected: id === choices.lastUsed })),
    ];
    hint = choices.hint ? `${choices.hint} ${setup}` : !choices.catalog?.length ? setup : undefined;
    if (choices.lastUsed && !choices.catalog) hint = "This project will reuse its last environment. " + hint;
  }
  return opts.json ? JSON.stringify({ providerId, environments, hint }) : [
    ...environments.map(({ name, selected, shared }) =>
      `${selected ? "*" : " "} ${name}${shared ? " (workspace)" : ""}`),
    hint,
  ].filter(Boolean).join("\n");
}
