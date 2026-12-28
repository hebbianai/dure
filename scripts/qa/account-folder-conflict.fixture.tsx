// Occupied target account folder disclosure and recovery (#3530), over the
// canned backend of `pnpm ui:capture`. `?scene=` picks:
//   - `menu`: resting account menu marking an occupied target "Folder in use"
//   - `empty`: conflict with no alternative account (offers Sign in separately)
//   - `few`: conflict with 3 accounts (offers Switch to spare + Sign in separately)
//   - `many`: conflict with 7 accounts (mixed occupied, signed-out, and usable)
// A scene ending in `-ko` renders in Korean.
import { createRoot } from "react-dom/client";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { ensureLangLoaded, listOf, setLang, t } from "@/lib/i18n";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "few";
const lang = asked.endsWith("-ko") ? "ko" : "en";
const scene = asked.replace(/-ko$/, "");

const signedIn = { signedIn: true, usage: null };
const signedOut = { signedIn: false, usage: null };

const ALL: AccountChoice[] = [
	{ id: "codex-home", name: "home", reading: signedIn },
	{
		id: "codex-work",
		name: "work",
		reading: signedIn,
		blocked: {
			check: "credential_overlay_wrong_type",
			names: ["skills", "sessions"],
			more: 0,
		},
	},
	{ id: "codex-spare", name: "spare", reading: signedIn },
	{ id: "codex-personal", name: "personal", reading: signedOut },
	{
		id: "codex-research",
		name: "research",
		reading: signedIn,
		blocked: {
			check: "credential_overlay_wrong_target",
			names: ["skills"],
			more: 2,
		},
	},
	{ id: "codex-nightly", name: "nightly", reading: signedIn },
	{ id: "codex-backup", name: "backup", reading: signedIn },
];

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;

	const choices =
		scene === "empty"
			? [ALL[0], ALL[1]]
			: scene === "many"
				? ALL
				: ALL.slice(0, 3);
	const showConflict = scene !== "menu";
	const conflictSentence = t("agents.accountSwitch.unchanged", {
		reason: t("agents.accountSwitch.accountFolder", {
			entries: listOf(["skills", "sessions"]),
		}),
	});
	const failure = showConflict
		? `account_switch_folder_in_use: ${conflictSentence}`
		: undefined;
	const folderConflict = showConflict
		? {
				...(scene !== "empty"
					? { switchAlternative: { id: "codex-spare", name: "spare" } }
					: {}),
				addAccount: () => {},
			}
		: undefined;

	createRoot(document.getElementById("root") as HTMLElement).render(
		<main
			className="min-h-screen bg-background text-foreground"
			style={{ display: "flex", justifyContent: "center", paddingTop: 28 }}
		>
			<AgentCredentialSwitcher
				provider="codex"
				accounts={choices}
				currentAccount={choices[0]}
				followsGlobal={false}
				accountBusy={false}
				disabled={false}
				disabledTitle=""
				variant="toolbar"
				failure={failure}
				folderConflict={folderConflict}
				onManageAccounts={() => {}}
				open
				onOpenChange={() => {}}
				onSwitch={() => {}}
				onApplyNow={() => {}}
				onCancel={() => {}}
			/>
		</main>,
	);
}

void render();
