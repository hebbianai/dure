import fs from "node:fs";
import path from "node:path";
import {
  assertSameEnergyRun,
  captureEnergyCounters,
  discoverEnergyFamily,
  energyEdge,
  energyPlan,
  summarizeEnergy,
} from "./lib/workspace-energy-evidence.mjs";
import { readWorkspacePerformanceDescriptor } from "./lib/workspace-performance-descriptor.mjs";
import { readWorkspacePerformanceProviderFixture } from "./lib/workspace-performance-provider-fixture.mjs";
import { readWorkspacePerformanceReport } from "./lib/workspace-performance-report.mjs";

const home = process.env.HOME;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const evidenceDirectory = process.env.DURE_QA_EVIDENCE_DIR;
const descriptorPath = process.env.DURE_QA_SERVER_DESCRIPTOR;
const scenario = process.env.DURE_QA_PERFORMANCE_SCENARIO ?? "baseline_15";
if (!home || !stateRoot || !evidenceDirectory) throw new Error("energy QA isolation incomplete");
const plan = energyPlan(process.env.DURE_QA_PERFORMANCE_PHASE);
const deadline = Date.now() + plan.clientTimeoutMs;
const points = new Map();
let family;
let report;
let providerFixture;
let summary;
let measurementError;
let lateReports = 0;
let familyError;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const save = () => {
  fs.mkdirSync(evidenceDirectory, { recursive: true, mode: 0o700 });
  const destination = path.join(evidenceDirectory, "last-status.json");
  fs.writeFileSync(`${destination}.tmp`, `${JSON.stringify({ report, providerFixture,
    points: [...points.values()], family, familyError, summary, measurementError, lateReports }, null, 2)}\n`, { mode: 0o600 });
  fs.renameSync(`${destination}.tmp`, destination);
};
// The page can answer late, while a cold Vite start reloads it or while the
// machine is busy. Wait that out; `assertSameEnergyRun` fails a run whose page
// started over after the first window edge was captured.
const readReport = async (descriptor) => {
  try {
    return await readWorkspacePerformanceReport(descriptor);
  } catch (error) {
    if (!error.beforeReady) throw error;
    lateReports += 1;
    return undefined;
  }
};
try {
  while (Date.now() < deadline) {
    const descriptor = readWorkspacePerformanceDescriptor({ descriptorPath, home, stateRoot });
    if (!descriptor) { await sleep(250); continue; }
    const current = await readReport(descriptor);
    if (!current) { save(); await sleep(250); continue; }
    report = current;
    providerFixture = readWorkspacePerformanceProviderFixture(stateRoot, scenario);
    const status = report.qaStatus;
    if (status?.state === "failed") throw new Error(`energy workload failed in ${status.phase}: ${status.error}`);
    if (status?.state === "complete") {
      if (!providerFixture.ready) throw new Error("isolated fake-provider evidence incomplete");
      summary = summarizeEnergy({ points: [...points.values()], evidence: status.energy, plan });
      save();
      console.log(`native workspace energy completed: ${JSON.stringify(summary)}`);
      break;
    }
    assertSameEnergyRun(status?.phase, [...points.values()]);
    const edge = energyEdge(status?.phase);
    // LaunchServices can briefly leave the app out of its list, so look the
    // family up while the first window settles and retry until it appears.
    if (!family && status?.phase?.startsWith("energy")) {
      try {
        family = await discoverEnergyFamily(descriptor.processId);
      } catch (error) {
        if (edge) throw error;
        familyError = error instanceof Error ? error.message : String(error);
      }
    }
    const key = edge && `${edge.ordinal}:${edge.edge}`;
    if (edge && !points.has(key)) {
      const counters = await captureEnergyCounters(family);
      // Keep a capture only if the window edge it bracketed is still current.
      const after = await readReport(descriptor);
      if (after?.qaStatus?.phase === status.phase) points.set(key, { ...edge, ...counters });
    }
    save();
    await sleep(250);
  }
  if (!summary) throw new Error("energy workload timed out");
} catch (error) {
  measurementError = error instanceof Error ? error.message : String(error);
  save();
  throw error;
}
