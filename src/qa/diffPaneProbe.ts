import { runShell } from "@/lib/ipc/process";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";

/** Diff Review pane smoke: creates a disposable Git repository (committed edit,
 * unstaged edit, untracked ASCII and Hangul files), opens the diff pane in
 * dockview, verifies DOM badges/filtering/line comments, and asserts the user's
 * git index remains unchanged. Triggered by `echo diffpane > qa.autorun`. */
export async function runDiffPaneProbe(): Promise<void> {
	const r: Record<string, string> = {};
	const repo = "/tmp/dure-diffpane-qa";
	const agentId = "qa-diffpane-agent";
	// Non-ASCII Hangul fixture name/content to exercise core.quotepath handling.
	const koreanFile = "\uD55C\uAE00.md";
	const koreanText = "\uC548\uB155";
	const wait = (ms: number) => new Promise((res) => setTimeout(res, ms));
	const rowsWith = (text: string) =>
		Array.from(document.querySelectorAll("button")).filter((button) =>
			button.textContent?.includes(text),
		);
	const editorText = () =>
		document.querySelector(".cm-content")?.textContent ?? "";
	let projectId = "";
	try {
		const setup = await runShell(
			`rm -rf ${repo} && mkdir -p ${repo} && cd ${repo} && ` +
				`git init -q -b main && ` +
				`printf 'one\\ntwo\\n' > a.txt && git add . && ` +
				`git -c user.email=qa@qa -c user.name=qa -c commit.gpgsign=false commit -q -m base && ` +
				`git checkout -q -b agent/qa-diff && printf 'one\\ntwo\\nthree\\n' > a.txt && ` +
				`git -c user.email=qa@qa -c user.name=qa -c commit.gpgsign=false commit -q -am change && ` +
				`printf 'one\\ntwo\\nthree\\nfour\\n' > a.txt && printf 'hello\\n' > new.txt && ` +
				`printf '${koreanText}\\n' > ${koreanFile} && echo done`,
		);
		r.setup = setup.code === 0 ? "OK" : `FAIL ${setup.stderr}`;
		const statusBefore = (await runShell(`cd ${repo} && git status --porcelain`))
			.stdout;

		const project = await useStore.getState().addLocalProject(repo);
		projectId = project.id;
		useStore.setState((s) => ({
			agents: [
				...s.agents,
				{
					id: agentId,
					name: "qa-diff",
					provider: "claude",
					projectId: project.id,
					worktreePath: repo,
					branch: "agent/qa-diff",
					sessionId: "qa-none",
					sessionKind: "pty",
				},
			],
		}));
		const { openDiffPanel } = await import("@/lib/workspace/dock/openScmPanel");
		openDiffPanel(useStore.getState().activeSpaceId, agentId, "qa-diff");
		await wait(3000);

		const text = document.body.textContent ?? "";
		r.panelTab = text.includes("Diff · qa-diff") ? "OK" : "FAIL";
		r.fileList =
			text.includes("a.txt") &&
			text.includes("new.txt") &&
			text.includes(koreanFile)
				? "OK"
				: "FAIL";
		r.totals = /\+4\s*−0/.test(text.replace(/\n/g, " "))
			? "OK"
			: `FAIL ${(text.match(/\+\d+ ?−\d+/) ?? []).join(",")}`;
		r.baseHeader = text.includes("main @") ? "OK" : "FAIL";
		r.addLines = String(document.querySelectorAll(".cm-diffline-add").length);
		r.allFilesDiff = editorText().includes("+four") ? "OK" : "FAIL";

		rowsWith("new.txt")[0]?.click();
		await wait(600);
		r.fileSelect =
			editorText().includes("hello") && !editorText().includes("+four")
				? "OK"
				: "FAIL";

		// The Korean fixture's raw numstat and diff-header paths must agree,
		// detecting a core.quotepath pinning regression.
		rowsWith(koreanFile)[0]?.click();
		await wait(600);
		r.koreanSelect = editorText().includes(koreanText) ? "OK" : "FAIL";

		useWindowSidebarStore.getState().setTab("spaces");
		await wait(300);

		let badgeBtn: Element | null = null;
		for (let i = 0; i < 12 && !badgeBtn; i++) {
			await wait(1000);
			badgeBtn = document.querySelector('button[title*="fork-point"]');
		}
		r.sidebarBadge =
			badgeBtn?.textContent?.replace(/\s+/g, "") === "+4−0"
				? "OK"
				: `FAIL ${badgeBtn?.textContent ?? "missing"}`;

		// Add a T3 line comment to the Korean fixture, then verify an English UI
		// failed send leaves it undelivered (session not found).
		const btnMatching = (re: RegExp) =>
			Array.from(document.querySelectorAll("button")).filter((button) =>
				re.test((button.textContent ?? "").trim()),
			);
		const commentTa = document.querySelector<HTMLTextAreaElement>(
			'textarea[placeholder*="Comment on"]',
		);
		if (commentTa) {
			const setter = Object.getOwnPropertyDescriptor(
				window.HTMLTextAreaElement.prototype,
				"value",
			)?.set;
			setter?.call(commentTa, "QA-comment-77: check this line");
			commentTa.dispatchEvent(new Event("input", { bubbles: true }));
			await wait(200);
			btnMatching(/^Add at L\d+$/)[0]?.click();
			await wait(300);
		}
		const withComment = document.body.textContent ?? "";
		r.lineCommentAdded =
			withComment.includes("QA-comment-77") && /:L\d+/.test(withComment)
				? "OK"
				: "FAIL";
		btnMatching(/^Send \(\d+\)$/)[0]?.click();
		await wait(1500);
		const afterSend = document.body.textContent ?? "";
		r.sendFailsUndelivered =
			afterSend.includes("session not found") &&
			afterSend.includes("QA-comment-77") &&
			!document.querySelector('[title="Delivered"]')
				? "OK"
				: "FAIL";

		const statusAfter = (await runShell(`cd ${repo} && git status --porcelain`))
			.stdout;
		r.indexUnchanged =
			statusBefore === statusAfter && statusAfter.includes("?? new.txt")
				? "OK"
				: `FAIL before=[${statusBefore}] after=[${statusAfter}]`;
	} catch (error) {
		r.error = String(error);
	} finally {
		// Project removal owns cleanup for its fake, sessionless Agent too.
		try {
			if (projectId) {
				const { removeProjectWithResources } = await import(
					"@/lib/agents/resourceLifecycle"
				);
				await removeProjectWithResources(projectId);
			}
		} catch (error) {
			r.cleanup = String(error);
		}
		await runShell(`rm -rf ${repo}`).catch(() => {});
	}
	qaLog("diffpane", r);
}
