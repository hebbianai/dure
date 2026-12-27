import { createRoot } from "react-dom/client";
import { AccountsPage } from "@/components/settings/AccountsPage";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { servedLogin } from "@/test/loginUsageFixture";
import "@/index.css";

const lang = new URLSearchParams(location.search).get("scene") === "ko" ? "ko" : "en";
const provider = "antigravity";
const accounts = ["ProductResearchAndDevelopmentInternational", "Personal", "Studio"].map((name, i) => ({
	id: `account-${i}`, provider, name, dir: `/fixture/accounts/antigravity-${i}`,
} as const));
const authority = testDureBackendRouteAuthority("local", "one");
const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke(command: string, args?: { operation?: string; body?: { providerId?: string } }): Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args) => {
	if (command === "account_login_identity") return { status: "authenticated", email: null, plan: null };
	if (command !== "dure_backend_request" || args?.operation !== "provider_recovery.get" || args.body?.providerId !== provider)
		return canned(command, args);
	const now = Math.floor(Date.now() / 1000);
	return {
		schemaVersion: 1,
		routeAuthority: authority,
		backendId: authority.backend.id,
		backendGeneration: authority.backend.generation,
		result: {
			schemaVersion: 1,
			policy: null,
			profiles: accounts.map(({ id }) => ({
				schemaVersion: 1, providerId: provider, referenceId: id, credentialGeneration: id,
			})),
			defaultFirstSetupOpen: false,
			logins: accounts.map(({ id }, i) => ({
				credentialGeneration: id,
				signedIn: i !== 2,
				firstSetupOpen: i !== 1,
				usage: servedLogin(id, {
					capturedAt: now,
					groupWindows: [{ group: "Gemini", window: "5h", usedPercent: 12 + 21 * i, resetsAt: now + 9000 }],
				}).usage,
			})),
		},
	};
};

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;
	useStore.setState({ installedAgents: [provider], accounts, activeAccounts: { antigravity: accounts[1].id } });
	createRoot(document.getElementById("root")!).render(
		<main className="p-4 text-foreground">
			<AccountsPage />
		</main>,
	);
}
void render();
