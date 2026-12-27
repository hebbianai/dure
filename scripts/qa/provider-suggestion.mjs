// Run once in the terminal of the installation being measured. Only read
// the already running local backend. Never start a service or submit a Run.
import { pathToFileURL } from "node:url";
import { recordedLocalBackend } from "../../cli/lib/backend-query-context.mjs";
import { performBackendProfileRequest } from "../../cli/lib/backend-transport.mjs";
import { isProviderModelSelection } from "../../cli/lib/contracts/provider-launch-selection.mjs";

const capability = "agent_spawn.suggest_provider.v1";
const catalog = "provider_catalog.read";

export async function measureSuggestions({
  local = recordedLocalBackend,
  request = performBackendProfileRequest,
  write = (row) => console.log(JSON.stringify(row)),
  now = () => performance.now(),
} = {}) {
  const profile = (await local())?.profile;
  if (profile?.transport?.kind !== "local" || !profile.expected?.capabilities?.includes(capability)) {
    write({ status: "unsupported" });
    return;
  }
  const read = async (operation, required, params) => {
    const { result } = await request(profile, {
      operation, requiredCapabilities: [required], body: { schemaVersion: 1, ...params },
    }, { deadlineMs: operation === catalog ? 15000 : 2500 });
    return result;
  };
  async function time(scenario, sample, selection, provider) {
    const started = now();
    let status = "failed";
    try {
      const answer = await read("agent_spawn.suggest_provider", capability, selection);
      if (answer?.schemaVersion === 1 && answer.providerNotice &&
          (!provider || (answer.providerId === provider && answer.model === selection.model))) {
        status = answer.providerNotice.leftOut?.length ? "partial"
          : answer.providerNotice.reason === "only_login" ? "only_login" : "ok";
      }
    } catch (error) {
      if (error?.details?.code === "agent_spawn_no_provider_room") status = "no_room";
    }
    write({ scenario, sample, status, elapsedMs: Math.round(now() - started) });
  }
  // Sample zero is the first request. The unnamed scenario asks Auto
  // across services. Catalog setup is outside the named measurements.
  async function series(scenario, selection, provider) {
    for (let sample = 0; sample <= 10; sample++) {
      await time(scenario, sample, selection, provider);
    }
  }
  await series("unnamed", {});
  for (const providerId of ["claude", "codex"]) {
    const list = await read(catalog, catalog, { providerId }).catch(() => null);
    const models = Array.isArray(list?.models) ? list.models : [];
    const model = (models.find((row) => row?.isDefault) ?? models[0])?.value;
    if (!isProviderModelSelection(model)) {
      write({ scenario: providerId + "_model", sample: 0, status: "catalog_unavailable" });
      continue;
    }
    await series(providerId + "_model", { model }, providerId);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  measureSuggestions().catch(() => {
    console.log(JSON.stringify({ status: "failed" }));
    process.exitCode = 1;
  });
}
