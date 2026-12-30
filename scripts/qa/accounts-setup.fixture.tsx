import { createRoot } from "react-dom/client";
import { AccountKeepsProvider } from "@/components/settings/AccountKeepRow";
import { AccountsPage } from "@/components/settings/AccountsPage";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { BACKEND_FEATURES } from "@/lib/platform/backendCompatibility";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { servedLogin } from "@/test/loginUsageFixture";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene");
const lang = scene === "fr" ? "fr" : scene?.endsWith("ko") ? "ko" : "en";
const provider = "antigravity";
const accounts = ["ProductResearchAndDevelopmentInternational", "Personal", "Studio"].map((name, i) => ({
	id: `account-${i}`, provider, name, dir: `/fixture/accounts/antigravity-${i}`,
} as const));
const authority = testDureBackendRouteAuthority("local", "one");
const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke(command: string, args?: { dir?: string; operation?: string; body?: { providerId?: string } }): Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args) => {
	if (command === "app_caps") {
		const caps = await canned(command, args) as { features: string[] };
		return { ...caps, features: [...caps.features, BACKEND_FEATURES.hmuxStandaloneCommand] };
	}
	if (command === "account_login_identity") return { status: args?.dir ? "authenticated" : "unknown", email: null, plan: null };
	if (command === "antigravity_setup_command") {
		return args?.dir === accounts[0].dir ? `agy --gemini_dir ${args.dir}/.gemini` : null;
	}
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
			defaultFirstSetupOpen: scene === "fr",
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

// Where an account says which projects it is kept for (#3734).
const keepAccounts = [{ id: "default", name: "Default" }, ...accounts].map(({ id, name }) => ({
	providerId: provider, accountId: id, label: name,
}));
const keepPlaces = scene?.startsWith("keep") ? [{
	profileId: "local",
	projects: ["notes", "cedar"].map((name) => ({
		projectId: name, projectName: name, restricted: false, accounts: [], outsideAgents: [],
	})),
	availableAccounts: keepAccounts,
	loading: false,
	keeps: {
		records: [{ account: keepAccounts[2], projectIds: ["notes", "cedar"] }],
		unreadable: [{ fileName: "damaged.json", error: "", account: keepAccounts[3] }],
		agents: [],
		schedules: [],
	},
}] : [];

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;
	useStore.setState({ installedAgents: [provider], accounts, activeAccounts: { antigravity: accounts[1].id } });
	const root = document.getElementById("root")!;
	if (scene === "dialog") {
		// Open the real setup action once its login observation arrives.
		const observer = new MutationObserver(() => {
			const button = root.querySelector<HTMLButtonElement>('[data-provider="antigravity"] [role="radio"] button[aria-describedby]');
			if (!button) return;
			observer.disconnect();
			button.click();
		});
		observer.observe(root, { childList: true, subtree: true });
	}
	if (scene?.startsWith("keep-menu")) {
		// The system login's menu holds the one entry, or its sign-in too.
		const observer = new MutationObserver(() => {
			const trigger = root.querySelector<HTMLElement>('[data-provider="antigravity"] [role="radio"] [data-part="actions"]');
			if (!trigger) return;
			observer.disconnect();
			trigger.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0 }));
		});
		observer.observe(root, { childList: true, subtree: true });
	}
	createRoot(root).render(
		<main className="p-4 text-foreground">
			<AccountKeepsProvider places={keepPlaces} canEdit onKeep={async () => {}}>
				<AccountsPage />
			</AccountKeepsProvider>
		</main>,
	);
}
void render();
