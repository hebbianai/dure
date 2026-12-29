// A canned host and terminal frame. No provider command leaves this page.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { GeminiExtensionNotice } from "@/components/agents/GeminiExtension";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { AccountsPage } from "@/components/settings/AccountsPage";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkSignInPanel } from "@/components/work/WorkSignInPanel";
import { WorkSignInPlace, useWorkSignIn } from "@/components/work/useWorkSignIn";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { BACKEND_FEATURES } from "@/lib/platform/backendCompatibility";
import { remoteHmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { viewportFrameRecord } from "@/test/terminalRecordFixtures";
import "@/index.css";

const [scene, language] = (new URLSearchParams(location.search).get("scene") ?? "local-en").split("-");
const lang = language === "ko" ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
const server = scene === "server";
const narrow = matchMedia("(max-width: 639px)").matches;
const ended = scene === "installed" || scene === "cancelled";
let registered = false;
const host = { id: "studio", name: "Studio", host: "backend.example.test", port: 22, user: "dure", auth: "auto" } as const;
const authority = testDureBackendRouteAuthority("backend", "one", server ? host.id : "local");
const agent = managedAgentFixture({
	provider: "gemini",
	...(server && { runtimeBinding: remoteHmuxManagedBinding("session-1", "desk", host.id, "nonce", "one", undefined, undefined, undefined, host.id) }),
});
useStore.setState({
	installedAgents: ["gemini"], sshHosts: [host], accounts: [], agents: [agent],
	uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" },
});

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke(command: string, args?: { operation?: string }): Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args) => {
	if (command === "app_caps") {
		const caps = await canned(command, args) as { features: string[] };
		return { ...caps, features: [...caps.features, BACKEND_FEATURES.hmuxStandaloneCommand] };
	}
	if (command === "hmux_structured_terminal_next") {
		const value = await canned(command, args);
		if ((value as ArrayBuffer).byteLength < 64) return value;
		return viewportFrameRecord({
			terminalEpoch: "perf-terminal-1", appliedIntentSeq: 0n, columns: 40, cursorColumn: 31,
			cellForegroundRgb: matchMedia("(prefers-color-scheme: dark)").matches ? 0xe5e5e5 : 0x252525,
			texts: ["Gemini CLI", "", "Installing dure-lifecycle-v2", "",
				scene === "cancelled" ? "Installation cancelled." : "Do you want to continue? (Y/n) "],
		}).buffer;
	}
	if (command !== "dure_backend_request" || args?.operation !== "provider_extension.gemini") return canned(command, args);
	return {
		schemaVersion: 1, routeAuthority: authority, backendId: authority.backend.id, backendGeneration: authority.backend.generation,
		result: { schemaVersion: 1, source: "/home/dure/.dure/gemini-extensions/dure-lifecycle-v2",
			homes: registered ? [] : [{ key: "a".repeat(64), home: "/home/dure", directory: null, dismissed: scene === "settings" }] },
	};
};

const root = document.getElementById("root")!;
if (scene === "terminal" || ended) {
	const observer = new MutationObserver(() => {
		const install = root.querySelector<HTMLButtonElement>('[data-slot="gemini-extension"] button');
		if (!install) return;
		observer.disconnect();
		install.click();
	});
	observer.observe(root, { childList: true, subtree: true });
}

function AgentScene() {
	const terminal = useWorkSignIn(() => {});
	const { panel } = terminal;
	useEffect(() => {
		if (!panel?.shell || panel.failed) return;
		// Both outcomes exit zero. Only the subsequent backend read distinguishes them.
		registered = scene === "installed";
		terminal.exited(0, panel.attemptId);
	}, [panel]);
	return (
		<div className={narrow ? "flex min-h-0 flex-1 flex-col" : "flex min-h-0 flex-1"}>
			<div className={narrow ? "min-w-0" : "min-w-0 flex-1"}>
				<WorkSignInPlace.Provider value={ended ? terminal.open : null}>
					<GeminiExtensionNotice agent={agent} />
				</WorkSignInPlace.Provider>
				<pre className="p-4 text-xs text-muted-foreground">~/projects/studio  main{"\n\n"}&gt; </pre>
			</div>
			{panel && (
				<div className={narrow ? "flex min-h-0 flex-1 justify-center" : "contents"}>
					<WorkSignInPanel signIn={terminal} behind={false} />
				</div>
			)}
		</div>
	);
}

createRoot(root).render(
	<TooltipProvider>
		{scene === "settings" ? (
			<main className="p-4 text-foreground"><AccountsPage embedded target={{ route: "providers", provider: "gemini" }} /></main>
		) : (
			<main className="flex h-screen flex-col text-foreground">
				<div className="flex items-center gap-2 border-b border-border px-3 py-2 text-sm">
					<ProviderGlyph provider="gemini" className="size-4" /> Gemini CLI · {server ? host.name : t("common.backend.thisComputer")}
				</div>
				<AgentScene />
			</main>
		)}
	</TooltipProvider>,
);
