import { createRoot } from "react-dom/client";
import { WorkNewComposer } from "@/components/work/WorkNewComposer";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { providerInstallCommand } from "@/lib/agents/providerInstallCommand";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { createAgentRunBackendFixture } from "@/test/dureAgentRunFixtures";
import type { Project } from "@/types";
import "@/index.css";

// This page uses the existing browser-only Tauri mock and canonical Run fixture.
// No command reaches a native backend or the machine's clipboard.
const project: Project = {
	id: "guide-project", name: "guide", path: "/qa/provider-guide",
	kind: "local", isRepo: false,
};
const backend = createAgentRunBackendFixture({ projectId: project.id });
const receipt = {
	closed: 0, copied: [] as string[], commands: [] as string[],
	starts: [] as unknown[],
	statusKeys: [] as unknown[],
	reasonCode: "provider_executable_not_found",
};
const fixtureWindow = window as unknown as {
	__TAURI_INTERNALS__: { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> };
	__DURE_PROVIDER_GUIDE__: unknown;
};
const invoke = fixtureWindow.__TAURI_INTERNALS__.invoke.bind(fixtureWindow.__TAURI_INTERNALS__);
fixtureWindow.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
	receipt.commands.push(command);
	if (command === "dure_backend_route_assert") return backend.invokeCommand(command, args);
	if (command === "dure_backend_request") {
        if (args.operation === "agent_spawn.suggest_name") {
            const envelope = await backend.invokeCommand(command, { ...args, operation: "provider_launch_defaults.get" }) as Record<string, unknown>;
            return { ...envelope, result: { schemaVersion: 1, name: "check-provider" } };
        }
        if (args.operation === "agent_spawn.status") {
            receipt.statusKeys.push((args.body as Record<string, unknown>).idempotencyKey);
            const envelope = await backend.invokeCommand(command, { ...args, operation: "provider_launch_defaults.get" }) as Record<string, unknown>;
            return { ...envelope, result: { schemaVersion: 1, receipt: null } };
        }
        if (args.operation === "agent_spawn.start") {
            receipt.starts.push(args.body);
            throw {
                code: "agent_spawn_provider_unavailable", message: "Provider setup fixture failure.",
                details: { reasonCode: receipt.reasonCode, disposition: "retry_same" },
            };
        }
		throw new Error(`Unexpected backend operation: ${args.operation}`);
	}
	if (command === "list_dir") return [];
	return invoke(command, args);
};
Object.defineProperty(navigator, "clipboard", {
	configurable: true,
	value: { writeText: async (value: string) => { receipt.copied.push(value); } },
});
useStore.setState((state) => ({
	projects: [project], agents: [], accounts: [], activeAccounts: {}, sshHosts: [],
	installedAgents: ["claude", "codex"], activeSpaceId: "guide-space",
	spaces: [{ id: "guide-space", name: "Guide" }],
	uiPrefs: { ...state.uiPrefs, interfaceMode: "basic", defaultProvider: "claude" },
	ensureProjectForPath: async () => project,
}));
fixtureWindow.__DURE_PROVIDER_GUIDE__ = {
	receipt,
	labels: {
		submit: t("agents.chat.send"), guide: t("agents.add.installationGuide"),
		retry: t("common.retry"),
		failure: t("ipc.dureRun.providerNotFound"),
		provider: t("common.agent"),
		copy: t("onboarding.checklist.copyCommand", { command: providerInstallCommand("claude")! }),
	},
	command: providerInstallCommand("claude"),
};
useWorkNewStore.setState({ open: true, choices: {
    projectId: project.id, hostId: null, provider: "claude", accountId: null,
    model: null, effort: null, permission: "inherit", name: null, reportsTo: null,
} });
useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ body: "Check provider setup" }));
createRoot(document.getElementById("root")!).render(
    <main className="flex h-screen flex-col"><WorkNewComposer onCancel={() => { receipt.closed += 1; }} /></main>,
);
