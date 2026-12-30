import { Popover } from "radix-ui";
import { createRoot } from "react-dom/client";
import { ProviderUsagePopoverContent } from "@/components/usage/ProviderUsagePopoverContent";
import { refreshBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { MENU_GLASS_FILL_CLASS } from "@/lib/ui/menuSurface";
import { accountMenuLimit } from "@/lib/usage/accountMenuLimit";
import { providerAccountMeter } from "@/lib/usage/accountUsageMeter";
import { usageProviderName } from "@/lib/usage/accountUsageProfiles";
import { usageSurface } from "@/lib/usage/providerUsageView";
import { cn } from "@/lib/utils";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { servedLogin } from "@/test/loginUsageFixture";
import type { AccountProfile } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "open-en";
const lang = scene.endsWith("-ko") ? "ko" : "en";
const mode = scene.replace(/-(en|ko)$/, "");
const provider = "claude" as const;

// Fixed reference clock so reset times stay deterministic across captures.
const NOW_SEC = Math.floor(new Date(2026, 4, 4, 11, 0, 0).getTime() / 1000);
const FULL_RESET_SEC = Math.floor(new Date(2026, 4, 7, 15, 0, 0).getTime() / 1000);

const WORK_DIR = "/fixture/accounts/claude-work";
const PERSONAL_DIR = "/fixture/accounts/claude-personal";
const SANDBOX_DIR = "/fixture/accounts/claude-sandbox";
const EXPIRED_DIR = "/fixture/accounts/claude-expired";

const ACCOUNTS: AccountProfile[] = [
	{ id: "acc-expired", provider, name: "expired", dir: EXPIRED_DIR },
	{ id: "acc-work", provider, name: "work", dir: WORK_DIR },
	{ id: "claude-work", provider, name: "work-alias", dir: WORK_DIR },
	{ id: "acc-personal", provider, name: "personal", dir: PERSONAL_DIR },
	{ id: "acc-sandbox", provider, name: "sandbox", dir: SANDBOX_DIR },
];

const authority = testDureBackendRouteAuthority("local", "fixture");
const bridge = (window as unknown as {
	__TAURI_INTERNALS__: {
		invoke(
			command: string,
			args?: {
				dir?: string;
				operation?: string;
				body?: { providerId?: string };
			},
		): Promise<unknown>;
	};
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);

bridge.invoke = async (command, args) => {
	if (command === "dure_backend_profiles") {
		return {
			schemaVersion: 1,
			profiles: [
				{
					id: "local",
					default: true,
					kind: "local",
					target: { source: "local", hostId: "local" },
					missingCapabilities: [],
					protocolSupported: true,
				},
			],
		};
	}
	if (command === "dure_backend_route_assert") return authority;
	if (command === "account_login_identity") {
		if (!args?.dir) {
			return { status: "authenticated", email: "alex@example.com", plan: "Max" };
		}
		if (args.dir === WORK_DIR) {
			return { status: "authenticated", email: "alex@example.com", plan: "Max" };
		}
		if (args.dir === PERSONAL_DIR) {
			return { status: "authenticated", email: "alex@example.com", plan: "Pro" };
		}
		if (args.dir === SANDBOX_DIR) {
			return { status: "unknown", email: "alex@example.com", plan: null };
		}
		if (args.dir === EXPIRED_DIR) {
			return { status: "unauthenticated", email: "alex@example.com", plan: null };
		}
		return { status: "unknown", email: null, plan: null };
	}
	if (
		command === "dure_backend_request" &&
		args?.operation === "provider_recovery.get" &&
		args.body?.providerId === provider
	) {
		return {
			schemaVersion: 1,
			routeAuthority: authority,
			backendId: authority.backend.id,
			backendGeneration: authority.backend.generation,
			result: {
				schemaVersion: 1,
				policy: null,
				profiles: [
					{
						schemaVersion: 1,
						providerId: provider,
						referenceId: "acc-work",
						credentialGeneration: "gen-work",
					},
					{
						schemaVersion: 1,
						providerId: provider,
						referenceId: "claude-work",
						credentialGeneration: "gen-work",
					},
					{
						schemaVersion: 1,
						providerId: provider,
						referenceId: "acc-personal",
						credentialGeneration: "gen-personal",
					},
				],
				defaultProviderIdentity: "user-synth:ws-work",
				logins: [
					{
						credentialGeneration: "gen-work",
						signedIn: true,
						providerIdentity: "user-synth:ws-work",
						usage: null,
					},
					{
						credentialGeneration: "gen-personal",
						signedIn: true,
						providerIdentity: "user-synth:ws-personal",
						usage: null,
					},
				],
			},
		};
	}
	return canned(command, args);
};

const emptyProvider = {
	input: 0,
	output: 0,
	cacheRead: 0,
	cacheWrite: 0,
	total: 0,
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	rateLimits: [],
};

const u5 = {
	claude: { ...emptyProvider, input: 120_000, output: 34_000, cacheWrite: 240_000, total: 394_000 },
	codex: emptyProvider,
	codexAccounts: [],
	codexLogins: [],
	claudeLogins: [
		servedLogin(null, {
			capturedAt: NOW_SEC - 60,
			source: "check",
			fiveHour: { usedPercent: 18, resetsAt: NOW_SEC + 7_800 },
			weekly: { usedPercent: 100, resetsAt: FULL_RESET_SEC },
		}),
		servedLogin("claude-work", {
			capturedAt: NOW_SEC - 60,
			source: "check",
			fiveHour: { usedPercent: 18, resetsAt: NOW_SEC + 7_800 },
			weekly: { usedPercent: 100, resetsAt: FULL_RESET_SEC },
		}),
		servedLogin("acc-personal", {
			capturedAt: NOW_SEC - 60,
			source: "check",
			fiveHour: { usedPercent: 14, resetsAt: NOW_SEC + 7_800 },
			weekly: { usedPercent: 32, resetsAt: NOW_SEC + 4 * 86_400 },
		}),
	],
};

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;

	// Seed the cached local backend snapshot so the popover consumes it read-only.
	await refreshBackendLogins("local", provider);

	useStore.setState({
		accounts: ACCOUNTS,
		activeAccounts: { claude: "claude-work" },
	});

	const surface = usageSurface(provider);
	const view = surface.view({
		u5,
		u24: u5,
		collector: "installed",
		nowSec: NOW_SEC,
		working: 1,
		account: ACCOUNTS[2],
		language: lang,
	});

	const root = document.getElementById("root")!;
	createRoot(root).render(
		<main className="flex min-h-screen items-start justify-center p-4 text-foreground">
			<Popover.Root open>
				<div
					data-slot="claude-usage-popover"
					className={cn(
						MENU_GLASS_FILL_CLASS,
						"w-usage-popover-width max-w-[calc(100vw-16px)] rounded-usage-popover p-2 text-foreground shadow-menu inset-ring-1 inset-ring-glass-menu-hairline",
					)}
				>
					<ProviderUsagePopoverContent
						provider={provider}
						title={usageProviderName(provider)}
						view={view}
						accountLimit={({ id, dir }) =>
							accountMenuLimit(
								providerAccountMeter(provider, u5, id, dir, NOW_SEC, null),
								NOW_SEC,
								surface.separateLimitName(),
							)
						}
						refresh={{
							busy: false,
							disabled: false,
							failed: false,
							showedLast: null,
							onRefresh: () => {},
							onShown: () => {},
						}}
						onAddAccount={() => {}}
					/>
				</div>
			</Popover.Root>
		</main>,
	);

	if (mode === "open" || mode === "other-sources") {
		const openMenu = () => {
			const trigger = root.querySelector<HTMLButtonElement>(
				'button[aria-haspopup="menu"]',
			);
			if (!trigger) return false;
			trigger.dispatchEvent(
				new PointerEvent("pointerdown", { bubbles: true, button: 0 }),
			);
			return true;
		};
		const expandOther = () => {
			const toggle = document.querySelector<HTMLElement>(
				'[data-slot="usage-account-other-sources-toggle"]',
			);
			if (!toggle || toggle.getAttribute("aria-expanded") === "true") {
				return Boolean(toggle);
			}
			toggle.click();
			return true;
		};
		const observer = new MutationObserver(() => {
			if (!document.querySelector('[role="menu"]')) {
				openMenu();
				return;
			}
			if (mode === "other-sources") {
				if (expandOther()) observer.disconnect();
			} else if (
				document.querySelectorAll('[data-slot="claude-subscription-usage"]')
					.length >= 4
			) {
				observer.disconnect();
			}
		});
		observer.observe(document.body, { childList: true, subtree: true });
		openMenu();
	}
}

void render();
