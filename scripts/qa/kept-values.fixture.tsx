// Settings › Kept passwords and keys (#4625) over a canned store. `?scene=`:
// `list` (the default) is two kept values; `left` has one that couldn't be
// removed; `forgotten` is after Forget. `-ko` shows a scene in Korean.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { KeptValuesSection } from "@/components/settings/KeptValuesSection";
import { PrivacyPage } from "@/components/settings/PrivacyPage";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { useStore } from "@/store";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "list";
const scene = asked.replace(/-ko$/, "");
const lang = asked.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const PROJECT = "/Users/dev/atlas/.git";
let values = [
	{ id: "a", label: "Registry, publish only", project: PROJECT, lastGiven: { atMs: Date.now() - 7_200_000, agent: "release-fix" } },
	{ id: "b", label: "Staging database", project: PROJECT, ...(scene === "left" ? { removing: true } : {}),
		...(scene === "server-pending" ? { project: "/srv/atlas", computer: "deploy@staging.example:22", login: "deploy", host: "staging.example", port: 22,
			lastGiven: { atMs: Date.now() - 7_200_000, agent: "release-fix" }, removing: true, localDeleted: true, pendingUntilMs: Date.now() + 3_600_000 } : {}) },
];
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args = {}) => {
	if (command === "hub_personal") return { personal: { on: true, features: ["agent_secret.kept.v1"] } };
	if (command !== "kept_values") return original(command, args);
	const request = args.request as { do: string; id?: string };
	if (request.do !== "forget") return { values };
	values = values.filter(({ id }) => id !== request.id);
	return { removed: 1, left: 0 };
};
useStore.setState({ sshHosts: [{ id: "stage", name: "Staging", host: "staging.example", user: "deploy", port: 22, auth: "auto" }], projects: [{ id: "atlas", name: "atlas", kind: "local", path: "/Users/dev/atlas", isRepo: true }] });

function KeptValuesFixture() {
	useEffect(() => {
		if (scene !== "forgotten") return;
		let presses = 0;
		const timer = setInterval(() => {
			const found = [...document.querySelectorAll("button")].filter((each) => each.textContent === t("settings.privacy.kept.forget"));
			if (found.length === 0 || presses === 2) return;
			// The row's own, then the one that confirms.
			(presses === 0 ? found[0] : document.querySelector<HTMLElement>('[role="alertdialog"] button:last-of-type'))?.click();
			presses += 1;
		}, 80);
		return () => clearInterval(timer);
	}, []);
	return (
		<TooltipProvider>
			<div className="h-screen overflow-y-auto bg-background p-6"><div className="max-w-2xl">{scene === "server-pending" ? <KeptValuesSection /> : <PrivacyPage />}</div></div>
		</TooltipProvider>
	);
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<KeptValuesFixture />);
