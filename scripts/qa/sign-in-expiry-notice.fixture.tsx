// Bundled 3-day sign-in expiry corner notice (#4749).
// `?scene=` picks one, few, or many bundled logins (`-ko` renders in Korean).
import { createRoot } from "react-dom/client";
import { SignInExpiryNotice } from "@/components/settings/SignInExpiryNotice";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { ExpiringSignInEntry } from "@/lib/usage/signInExpiryNotice";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "few";
const lang = asked.endsWith("-ko") ? "ko" : "en";
const scene = asked.replace(/-ko$/, "");

const now = Date.now();
const DAY_MS = 24 * 60 * 60 * 1000;
const inHours = (hours: number) => now + hours * 60 * 60 * 1000;
const inDays = (days: number) => now + days * DAY_MS;

const ALL: ExpiringSignInEntry[] = [
	{
		key: "local\0claude\0gen-work",
		backendProfileId: "local",
		provider: "claude",
		accountName: "work",
		loginExpiresAtMs: inHours(4),
	},
	{
		key: "local\0claude\0gen-personal",
		backendProfileId: "local",
		provider: "claude",
		accountName: "personal",
		loginExpiresAtMs: inDays(1),
	},
	{
		key: "build-box\0claude\0gen-build",
		backendProfileId: "build-box",
		serverName: "build-box",
		provider: "claude",
		accountName: "ci-runner",
		loginExpiresAtMs: inDays(3),
	},
	{
		key: "local\0claude\0gen-research",
		backendProfileId: "local",
		provider: "claude",
		accountName: "research",
		loginExpiresAtMs: inDays(4),
	},
	{
		key: "local\0claude\0gen-design",
		backendProfileId: "local",
		provider: "claude",
		accountName: "design",
		loginExpiresAtMs: inDays(5),
	},
	{
		key: "gpu-lab\0claude\0gen-nightly",
		backendProfileId: "gpu-lab",
		serverName: "gpu-lab",
		provider: "claude",
		accountName: "nightly",
		loginExpiresAtMs: inDays(6),
	},
	{
		key: "local\0claude\0gen-spare",
		backendProfileId: "local",
		provider: "claude",
		accountName: "spare",
		loginExpiresAtMs: inDays(7) - 60_000,
	},
];

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;
	const entries =
		scene === "one" ? [ALL[1]] : scene === "many" ? ALL : ALL.slice(0, 3);
	createRoot(document.getElementById("root") as HTMLElement).render(
		<main className="min-h-screen bg-background text-foreground">
			<SignInExpiryNotice
				notice={{
					bundle: { primary: entries[0], entries },
					signIn() {},
					dismiss() {},
				}}
			/>
		</main>,
	);
}

void render();
