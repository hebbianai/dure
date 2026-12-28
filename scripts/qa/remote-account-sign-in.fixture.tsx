// Adding an account on a remote backend and signing one in again (#2298), over
// the canned backend of `pnpm ui:capture`. `?scene=` picks what shows: the
// account menu with no account, a few and many (`menu-empty`, `menu-few`,
// `menu-many`), Settings → Accounts for that server (`settings`), and the
// dialog: naming a new account (`name`), the page and code (`code`), a page
// whose code goes back (`paste`), a failure (`failed`), the account being added
// (`finishing`) and the end (`done`).
// A scene ending in `-ko` reads in Korean.
import { createRoot } from "react-dom/client";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { BackendSignInDialog } from "@/components/agents/BackendSignInDialog";
import { useBackendSignIn } from "@/components/agents/useBackendSignIn";
import { AccountsPage } from "@/components/settings/AccountsPage";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import {
	testDureBackendProfile,
	testDureBackendRouteAuthority,
} from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import type { Provider } from "@/types";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "menu-few";
const lang = asked.endsWith("-ko") ? "ko" : "en";
const scene = asked.replace(/-ko$/, "");
const SERVER = "build-box";
const NAMES = ["work", "personal", "research", "design", "nightly", "backup", "team", "spare"];
const now = new Date();
const todayAt = (hour: number, minute: number) =>
	new Date(now.getFullYear(), now.getMonth(), now.getDate(), hour, minute, 0).getTime();
const inDays = (days: number) => now.getTime() + days * 24 * 60 * 60 * 1000;
const signedOutDetails = [
	{ sinceMs: todayAt(22, 41), lastSeen: "login_refused" as const },
	{ sinceMs: todayAt(19, 15), lastSeen: "login_expired" as const },
	{ sinceMs: todayAt(8, 5), lastSeen: "no_stored_login" as const },
];
const signedOut = (slot: number) => ({
	signedIn: false,
	signedOut: signedOutDetails[slot % signedOutDetails.length],
	usage: null,
});
const signedIn = { signedIn: true, usage: null };
const expiringIn = (days: number) => ({
	signedIn: true,
	loginExpiresAtMs: inDays(days),
	usage: null,
});
const accounts = (count: number, providerPrefix = "claude"): AccountChoice[] =>
	NAMES.slice(0, count).map((name, index) => ({
		id: `${providerPrefix}-${name}`,
		name,
		reading:
			index % 3 === 1
				? signedOut(Math.floor(index / 3))
				: index === 0
					? expiringIn(1)
					: index === 2
						? expiringIn(6)
						: index === 3
							? expiringIn(14)
							: signedIn,
	}));

const authority =
	scene === "settings-local"
		? testDureBackendRouteAuthority("local", "g1", "local")
		: testDureBackendRouteAuthority(SERVER, "g1", SERVER);
const signIn = (providerId: string, directory: string) => ({
	signInId: "0123456789abcdef0123456789abcdef",
	providerId,
	profileDirectoryName: directory,
	revision: 1,
	asksForCode: false,
	expiresAtMs: Date.now() + 900_000,
	...(scene === "failed"
		? { stage: "failed", failure: { code: "provider_sign_in_expired" } }
		: scene === "done" || scene === "finishing"
			? { stage: "signed_in" }
			: scene === "paste"
				? {
						stage: "waiting_for_person",
						asksForCode: true,
						url: `https://claude.ai/oauth/authorize?code=true&client_id=9d1c250a&response_type=code&scope=user%3Aprofile+user%3Ainference&code_challenge=${"k3J9".repeat(11)}&state=${"Zt7q".repeat(11)}`,
					}
				: {
						stage: "waiting_for_person",
						url: "https://auth.openai.com/codex/device",
						code: "ZML1-2ZVMR",
					}),
});
const internals = (
	window as unknown as {
		__TAURI_INTERNALS__: {
			invoke(command: string, args?: Record<string, never>): Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
const canned = internals.invoke.bind(internals);
internals.invoke = async (command, args) => {
	if (command === "account_login_identity") {
		const { dir } = (args ?? {}) as { dir?: string };
		if (dir?.endsWith("-personal")) return { status: "unauthenticated", email: "personal@example.com", plan: "Pro" };
		return {
			status: "authenticated",
			email: dir ? `${dir.split("/").pop()}@example.com` : "default@example.com",
			plan: "Max",
		};
	}
	if (command === "dure_backend_profiles")
		return {
			schemaVersion: 1,
			profiles: [
				testDureBackendProfile("local", "local", { default: scene === "settings-local" }),
				testDureBackendProfile(SERVER, "ssh", { default: scene !== "settings-local" }),
			],
		};
	if (command !== "dure_backend_request") return canned(command, args);
	const { operation, body } = args as unknown as {
		operation: string;
		body: { providerId: string; profileDirectoryName?: string; referenceId?: string };
	};
	if (
		operation.endsWith("sign_in.read") ||
		(scene === "finishing" && operation.endsWith(".register"))
	)
		return new Promise(() => {});
	const listed = accounts(4, body.providerId);
	const result = operation.includes(".sign_in.")
		? { signIn: signIn(body.providerId, body.profileDirectoryName ?? "codex-1") }
		: operation === "provider_credential_profile.register"
			? {
					profile: {
						schemaVersion: 1,
						providerId: body.providerId,
						referenceId: body.referenceId,
						credentialGeneration: "generation-new",
					},
				}
			: {
					policy: null,
					profiles: listed.map(({ id }) => ({
						schemaVersion: 1,
						providerId: body.providerId,
						referenceId: id,
						credentialGeneration: `generation-${id}`,
					})),
					logins: listed.map(({ id, reading }) => ({
						credentialGeneration: `generation-${id}`,
						...reading,
					})),
				};
	return {
		schemaVersion: 1,
		backendId: authority.backend.id,
		backendGeneration: authority.backend.generation,
		routeAuthority: authority,
		result: { schemaVersion: 1, ...result },
	};
};

function Menu({ choices }: { choices: readonly AccountChoice[] }) {
	const signIn = useBackendSignIn({
		provider: "claude",
		backend: { profileId: SERVER, loginDirectory: (id) => id },
		server: SERVER,
		accounts: choices,
	});
	return (
		<div style={{ display: "flex", justifyContent: "center", paddingTop: 32 }}>
			<AgentCredentialSwitcher
				provider="claude"
				accounts={choices}
				currentAccount={choices[0]}
				signIn={signIn.actions}
				hostName={SERVER}
				followsGlobal={false}
				accountBusy={false}
				disabled={false}
				disabledTitle=""
				variant="value"
				open
				onOpenChange={() => {}}
				onSwitch={() => {}}
				onApplyNow={() => {}}
				onCancel={() => {}}
			/>
			{signIn.dialog}
		</div>
	);
}

function Dialog() {
	const provider: Provider = scene === "paste" ? "claude" : "codex";
	return (
		<BackendSignInDialog
			target={{
				profileId: SERVER,
				server: SERVER,
				provider,
				accounts: accounts(2),
				...(scene === "name"
					? {}
					: { account: { name: "personal", directory: `${provider}-personal` } }),
			}}
			onClose={() => {}}
		/>
	);
}

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;
	const counts: Record<string, number> = { "menu-empty": 0, "menu-few": 3, "menu-many": 8 };
	if (scene === "settings-local") {
		useStore.setState({
			accounts: [
				{ id: "claude-work", provider: "claude", name: "work", dir: "/home/user/.dure/accounts/claude-work" },
				{ id: "claude-personal", provider: "claude", name: "personal", dir: "/home/user/.dure/accounts/claude-personal" },
				{ id: "claude-research", provider: "claude", name: "research", dir: "/home/user/.dure/accounts/claude-research" },
				{ id: "claude-design", provider: "claude", name: "design", dir: "/home/user/.dure/accounts/claude-design" },
			],
		});
	}
	createRoot(document.getElementById("root") as HTMLElement).render(
		scene in counts ? (
			<Menu choices={accounts(counts[scene])} />
		) : scene === "settings" ? (
			<main className="text-foreground" style={{ width: 680, margin: "24px auto" }}>
				<AccountsPage embedded target={{ route: "accounts", server: SERVER, provider: "claude" }} />
			</main>
		) : scene === "settings-local" ? (
			<main className="text-foreground" style={{ width: 680, margin: "24px auto" }}>
				<AccountsPage embedded target={{ route: "accounts", server: "local", provider: "claude" }} />
			</main>
		) : (
			// The dialog draws outside the root, where the capture waits for a child.
			<main>
				<Dialog />
			</main>
		),
	);
}

void render();
