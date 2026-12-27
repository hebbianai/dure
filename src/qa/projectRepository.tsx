import { flushSync } from "react-dom";
import type { Root } from "react-dom/client";
import { WorkNewComposer } from "@/components/work/WorkNewComposer";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { chosenCheckout } from "@/lib/work/newAgentCheckout";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";

import { t } from "@/lib/i18n";
import { gitExecLocal, homeDir } from "@/lib/ipc";
import { qaLog } from "@/lib/qa/qaLog";
import { durableAppStorage, DURABLE_APP_STORE_NAME, useStore } from "@/store";
import type { Project } from "@/types";

const pause = () => new Promise<void>((resolve) => setTimeout(resolve, 30));
async function wait(check: () => boolean) {
	const deadline = Date.now() + 15_000;
	while (!check()) {
		if (Date.now() > deadline)
			throw new Error(`Repository QA timed out: ${document.body.textContent}`);
		await pause();
	}
}
const press = (target: Element | null | undefined, key: string) =>
	flushSync(() => target?.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true })));
/** The run menu's "Works in", there only for a repository. */
const place = () =>
	[...document.querySelectorAll('[role="menuitem"]')].find((item) =>
		item.textContent?.startsWith(t("work.new.worksIn")),
	);
const placeChoices = () => [...document.querySelectorAll('[role="menuitemradio"]')];

/** Real native Git, persistence and the shared New composer, in a disposable offscreen
 * WebView. No provider starts, worktrees, or user input/focus are involved. */
export async function runProjectRepositoryFixture(root: Root, proof: string) {
	try {
		await useStore.persist.rehydrate();
		const home = await homeDir();
		if (
			!home.includes("/dure-project-repository.") ||
			!home.endsWith("/home")
		) {
			throw new Error("Repository QA requires its isolated HOME");
		}
		const project: Project = {
			id: "qa-repo",
			name: "QA project",
			path: `${home}/repo`,
			kind: "local",
			isRepo: false,
		};
		useStore.setState({
			projects: [project],
			agents: [],
			accounts: [],
			activeAccounts: {},
			installedAgents: ["codex"],
		});
		await durableAppStorage.flush();
		const showQuick = (projectId: string, key: string) => {
      useWorkNewStore.setState({ open: true, choices: { projectId, hostId: null, provider: "codex", accountId: null, model: null, effort: null, permission: "inherit", name: null, reportsTo: null } });
      useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ body: "Keep this draft" }));
      flushSync(() => root.render(<WorkNewComposer key={key} autoFocus={false} />));
      press(document.querySelector(`button[aria-label="${t("work.new.runSettings")}"]`), "Enter");
    };
		showQuick(project.id, "stale");
		const hiddenBefore = !place();
		await wait(() => Boolean(place()));
		const recovered = useStore.getState().projects[0];
		// The worktree that setup made is read from the real repository.
		press(place(), "Enter");
		const worktree = () =>
			placeChoices().find((item) => item.textContent?.startsWith("qa/linked"));
		await wait(() => Boolean(worktree()));
		press(worktree(), "Enter");
		const worktreeChosen =
			chosenCheckout(useWorkNewStore.getState().choices!).kind === "existing";
		const draftPreserved =
			document.querySelector("textarea")?.value === "Keep this draft";
		await durableAppStorage.flush();
		const persisted = await durableAppStorage.read(
			DURABLE_APP_STORE_NAME,
			(saved) => saved?.state.projects[0],
		);

		// Reopening New consumes the refreshed stored project as well.
		flushSync(() => root.render(null));
		useStore.setState({ projects: [project] });
		await durableAppStorage.flush();
		showQuick(project.id, "second-entry");
		await wait(() => Boolean(place()));
		const fullFormRecovered = useStore.getState().projects[0]?.isRepo === true;

		const plain: Project = {
			...project,
			id: "plain",
			path: `${home}/plain`,
			name: "Plain folder",
		};
		useStore.setState({ projects: [plain] });
		showQuick(plain.id, "plain");
		await wait(
			() =>
				document.body.textContent?.includes(t("agents.worktree.notGitRepo")) ===
				true,
		);
		const plainHidden = !place();
		const initialized = await gitExecLocal(plain.path, ["init", "--quiet"]);
		if (initialized.code !== 0) throw new Error(initialized.stderr);
		const retry = [...document.querySelectorAll("button")].find(
			(button) => button.textContent === t("panels.git.availability.recheck"),
		);
		if (!retry) throw new Error("Missing repository retry action");
		retry.click();
		await wait(() => Boolean(place()));
		const retryRecovered = useStore.getState().projects[0]?.isRepo === true;

		const missing = {
			...plain,
			id: "missing",
			path: `${home}/missing`,
			name: "Unavailable folder",
		};
		useStore.setState({ projects: [missing] });
		showQuick(missing.id, "unknown");
		await wait(
			() =>
				document.body.textContent?.includes(
					t("agents.worktree.repositoryUnknown"),
				) === true,
		);
		const unknownDistinct = !document.body.textContent?.includes(
			t("agents.worktree.notGitRepo"),
		);
		const passed =
			hiddenBefore &&
			recovered?.id === project.id &&
			recovered.isRepo &&
			persisted?.isRepo &&
			draftPreserved &&
			worktreeChosen &&
			fullFormRecovered &&
			plainHidden &&
			retryRecovered &&
			unknownDistinct &&
			useStore.getState().agents.length === 0;
		qaLog("project-repository", {
			proof,
			passed,
			hiddenBefore,
			draftPreserved,
			worktreeChosen,
			fullFormRecovered,
			plainHidden,
			retryRecovered,
			unknownDistinct,
			persisted: persisted?.isRepo,
			userAgent: navigator.userAgent,
		});
	} catch (error) {
		qaLog("project-repository", { proof, passed: false, error: String(error) });
	}
}
