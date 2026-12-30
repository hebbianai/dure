import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { AutomationFlow, type AutomationStep } from "@/components/automations/AutomationFlow";
import { newScheduleDraft, type ScheduleDraft } from "@/lib/automations/scheduleContract";
import { AutomationsPane } from "@/components/automations/AutomationsPane";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene");
const lang = scene?.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
const baselinePath = "/output/playwright/schedule-workspace/AutomationFlow.before.tsx";
const Flow = new URLSearchParams(location.search).has("before")
  ? (await import(/* @vite-ignore */ baselinePath)).AutomationFlow as typeof AutomationFlow
  : AutomationFlow;
function Fixture() {
  const [draft, setDraft] = useState<ScheduleDraft>(() => ({ ...newScheduleDraft(), name: "Daily operations" }));
  const [step, setStep] = useState<AutomationStep>("agent");
  return <main className="mx-auto h-screen max-w-5xl overflow-y-auto p-6 text-foreground">
    <h1 className="mb-4 text-lg font-semibold">Daily operations</h1>
    <Flow draft={draft} profileId="local" setDraft={setDraft} step={step} setStep={setStep} disabled={false} projects={[{ id: "operations", displayName: "Operations folder" }]} />
    <output aria-label="Saved workspace policy">{draft.runTemplate?.worktree?.kind ?? "dedicated"}</output>
  </main>;
}
function setUpSchedules() {
  const now = Math.floor(Date.now() / 60_000) * 60_000;
  const schedule = (name: string, enabled: boolean, reason?: string) => ({
    schemaVersion: 1, scheduleId: name, revision: 2, name, enabled, timezone: "UTC",
    expression: `${new Date(now - 900_000).getUTCMinutes()} * * * *`,
    runTemplate: { projectId: "atlas", providerId: "claude", prompt: "Review" },
    createdAtMs: now - 86_400_000, updatedAtMs: now - 300_000,
    ...(reason && { autoPause: { reason, atMs: now - 300_000 } }),
  });
  const schedules = [
    schedule("Atlas", false, "sign_in"), schedule("Juniper", false, "usage_limit"),
    schedule("Harbor", false), schedule("Orchid", true),
  ];
  const runs = ["sign_in", "question", "usage_limit"].map((blockedReason, i) => {
    const minutes = 15 + i * 60;
    const at = now - minutes * 60_000;
    return {
      schemaVersion: 2, scheduleId: "Atlas", scheduleRevision: 1,
      trigger: { kind: "scheduled", scheduledForMs: at },
      idempotencyKey: `atlas-${minutes}`, operationId: `review-${minutes}`,
      launchState: "started", blockedReason, createdAtMs: at, updatedAtMs: at + 600_000,
    };
  });
  const backend = { id: "backend-local", generation: "g1" };
  const routeAuthority = {
    schemaVersion: 1, profileId: "local", revision: `sha256:${"a".repeat(64)}`,
    backend, target: { source: "local", hostId: "local" },
  };
  const bridge = (window as unknown as { __TAURI_INTERNALS__: {
    invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
  } }).__TAURI_INTERNALS__;
  const original = bridge.invoke.bind(bridge);
  bridge.invoke = async (command, args = {}) => {
    if (command !== "dure_backend_request") return original(command, args);
    const body = args.body as Record<string, unknown>;
    let result: Record<string, unknown>;
    switch (args.operation) {
      case "schedule.list": result = { schedules, complete: true }; break;
      case "schedule.occurrences": result = { occurrences: body.scheduleId === "Atlas" ? runs : [] }; break;
      case "schedule.inspect":
        result = { occurrence: runs.find((run) => run.idempotencyKey === body.idempotencyKey), resultMarkdown: null };
        break;
      case "agent_spawn.folder_questions": result = { questions: [] }; break;
      case "projects.list": result = { projects: [{ id: "atlas", displayName: "Atlas" }], complete: true }; break;
      case "orchestration.invoke":
        result = { apiVersion: "dure.orchestration/v1", method: body.method, receipt: { schemaVersion: 1, workflows: [] } };
        break;
      default: return original(command, args);
    }
    return { schemaVersion: 1, routeAuthority, backendId: backend.id, backendGeneration: backend.generation,
      result: { schemaVersion: 1, ...result } };
  };
}

function Schedules() {
  useEffect(() => {
    if (!scene?.startsWith("runs")) return;
    const timer = setInterval(() => {
      const row = [...document.querySelectorAll("button")].find((button) => button.textContent?.includes("Atlas"));
      if (!row || row.disabled) return;
      clearInterval(timer);
      row.click();
      const tabs = setInterval(() => {
        const runsTab = [...document.querySelectorAll("button")].find((button) => button.textContent === t("automations.runs"));
        if (!runsTab) return;
        clearInterval(tabs);
        runsTab.click();
      }, 50);
    }, 50);
    return () => clearInterval(timer);
  }, []);
  return <TooltipProvider><main className="flex h-screen flex-col bg-background text-foreground"><AutomationsPane /></main></TooltipProvider>;
}

if (scene) setUpSchedules();
createRoot(document.getElementById("root")!).render(scene ? <Schedules /> : <Fixture />);
