import { FolderKey } from "lucide-react";
import { Fragment, useId, useState } from "react";
import { followTrust } from "@/components/agents/FolderQuestionCard";
import { useServerName } from "@/components/agents/useFolderQuestionNames";
import { CornerNotice } from "@/components/common/CornerNotice";
import { FilePath } from "@/components/common/FilePath";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { folderTrustNames, goOnWhereTrusted } from "@/lib/agents/folderQuestions";
import { t } from "@/lib/i18n";
import { trustServerProjects } from "@/lib/ipc/dureFolderQuestions";
import { asRecord } from "@/lib/payloadGuards";
import { goesByOtherApp, unpinnedServerLine } from "@/lib/settings/serverPhones";
import { type EarlierProject, type EarlierProjects, stillAsShown } from "@/lib/spaces/earlierProjects";
import { showErrorToast } from "@/lib/toast";
import { visiblePath } from "@/lib/ui/visibleText";
import { cn } from "@/lib/utils";

function refusalLine(error: unknown, server: string): string {
	const late = asRecord(error)?.code === "folder_trust_answer_expired";
	return (
		unpinnedServerLine(error, server) ??
		t(late ? "agents.earlierProjects.lateAnswer" : "agents.earlierProjects.failed", { server })
	);
}

/** How far the answer for one server is: the folders left out, whether it is on
 *  its way, and whether the server went by another computer's app. Kept outside
 *  the card, which is mounted anew when it comes back to the corner. */
type AnswerProgress = { leftOut: ReadonlySet<string>; busy: boolean; taken: boolean };
const UNANSWERED: AnswerProgress = { leftOut: new Set(), busy: false, taken: false };

/** A project by its name, the folder that trusting it means, and its own where
 *  that is another. */
function ProjectFolders({ name, folder, paths }: Pick<EarlierProject, "name" | "folder" | "paths">) {
	return (
		<span className="block min-w-0 flex-1">
			<span className="block text-sm break-words">{name}</span>
			{[folder, ...paths.filter((path) => path !== folder)].map((path) => (
				<span key={path} className="block text-xs leading-4">
					<FilePath path={visiblePath(path)} className="text-xs leading-4 text-muted-foreground" />
				</span>
			))}
		</span>
	);
}

/** The corner card that asks once, for one server, which of the projects the
 *  person added there before they trust (#4448). As on the card of a waiting
 *  start, it never takes the focus, Don't trust comes before Trust, and a press
 *  that began while the card or its list was new answers nothing.
 *
 *  A server can go by the Dure app on another computer. The card then says so and
 *  offers to replace it, as a question of its own under the same guards. */
function EarlierProjectsCard({
	earlier,
	progress: { leftOut, busy, taken },
	onProgress,
	onAnswered,
	onFailed,
}: {
	earlier: EarlierProjects;
	progress: AnswerProgress;
	onProgress: (next: Partial<AnswerProgress>) => void;
	onAnswered: (earlier: EarlierProjects) => void;
	/** What the server recorded of the answer isn't known: it is read again. */
	onFailed: (server: string) => Promise<void>;
}) {
	const { server, projects } = earlier;
	const name = useServerName(server) ?? server;
	const shown = projects.map(({ folder, paths }) => [folder, paths]);
	const { answers, pressHandlers } = useHeldAnswers(undefined, [taken, shown]);
	const titleId = useId();
	const effectId = useId();
	const count = projects.length;
	// The buttons alone decide about a single one.
	const chosen = count === 1 ? projects : projects.filter(({ folder }) => !leftOut.has(folder));
	const trust = async (replace: boolean) => {
		onProgress({ busy: true });
		try {
			if (!(await stillAsShown(server, chosen))) {
				showErrorToast(t("agents.earlierProjects.changed", { server: name }));
				await onFailed(server);
				return onProgress({ busy: false, taken: false });
			}
			await trustServerProjects(
				server,
				chosen.flatMap(({ paths }) => paths),
				replace,
			);
		} catch (error) {
			if (goesByOtherApp(error)) return onProgress({ busy: false, taken: true });
			console.error("[earlier projects]", server, error);
			showErrorToast(refusalLine(error, name));
			await onFailed(server);
			return onProgress({ busy: false, taken: false });
		}
		onAnswered(earlier);
		onProgress(UNANSWERED);
		await goOn(server);
	};
	return (
		<section
			aria-labelledby={titleId}
			aria-describedby={effectId}
			data-slot="earlier-projects"
			{...pressHandlers}
			className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
		>
			<div className="flex items-start gap-2.5">
				<FolderKey className="mt-1 size-4 shrink-0 text-muted-foreground" aria-hidden />
				<h2 id={titleId} className="min-w-0 flex-1 text-base font-semibold">
					<KeepWhole
						text={t(
							count === 1 ? "agents.earlierProjects.title.one" : "agents.earlierProjects.title.other",
							{ count, server: name },
						)}
						name={name}
					/>
				</h2>
			</div>
			{/* Trust covers the rows out of sight too, so it shows that there are more. */}
			<ScrollArea
				edgeFade
				type="auto"
				className="mt-3 rounded-md bg-muted"
				viewportClassName="max-h-56"
			>
				<ul className="px-2.5 py-1">
					{projects.map(({ folder, name: project, paths }) => (
						<li key={folder} className="py-1.5">
							{count === 1 ? (
								<ProjectFolders name={project} folder={folder} paths={paths} />
							) : (
								<label className="flex items-start gap-2">
									<input
										type="checkbox"
										className="mt-0.5 shrink-0"
										checked={!leftOut.has(folder)}
										disabled={busy || taken}
										onChange={({ target: { checked } }) => {
											const after = new Set(leftOut);
											if (checked) after.delete(folder);
											else after.add(folder);
											onProgress({ leftOut: after });
										}}
									/>
									<ProjectFolders name={project} folder={folder} paths={paths} />
								</label>
							)}
						</li>
					))}
				</ul>
			</ScrollArea>
			<p
				id={effectId}
				className={cn("mt-3 text-sm", !taken && "text-muted-foreground")}
			>
				<KeepWhole
					text={
						taken
							? t("settings.mobile.answers.otherAppReplace", { server: name })
							: t(
									count === 1
										? "agents.earlierProjects.effect.one"
										: "agents.earlierProjects.effect.other",
									{ server: name, page: t("common.agent") },
								)
					}
					name={name}
				/>
			</p>
			<div className="mt-4 flex items-center justify-end gap-2">
				{/* New buttons for the new question: neither starts out with the focus. */}
				{taken ? (
					<Fragment key="replace">
						<Button
							type="button"
							size="sm"
							variant="outline"
							disabled={busy}
							onClick={(click) => {
								if (answers(click)) onProgress({ taken: false });
							}}
						>
							{t("common.cancel")}
						</Button>
						<Button
							type="button"
							size="sm"
							disabled={busy}
							onClick={(click) => {
								if (answers(click)) void trust(true);
							}}
						>
							{t("agents.folderTrust.replace")}
						</Button>
					</Fragment>
				) : (
					<Fragment key="answer">
						<Button
							type="button"
							size="sm"
							variant="outline"
							disabled={busy}
							onClick={(click) => {
								if (answers(click)) onAnswered(earlier);
							}}
						>
							{t("agents.folderTrust.dontTrust")}
						</Button>
						<Button
							type="button"
							size="sm"
							disabled={busy || chosen.length === 0}
							onClick={(click) => {
								if (answers(click)) void trust(false);
							}}
						>
							{chosen.length === count || chosen.length === 0
								? t("agents.folderTrust.trust")
								: t("agents.earlierProjects.trustSome", { count: chosen.length })}
						</Button>
					</Fragment>
				)}
			</div>
		</section>
	);
}

/** The starts that began to wait there meanwhile go on where they are trusted now. */
async function goOn(server: string): Promise<void> {
	try {
		for (const { question, outcome } of await goOnWhereTrusted(server))
			followTrust(outcome, {
				provider: folderTrustNames(question, []).provider,
				folder: visiblePath(question.folder),
				agent: question.agentName,
				profile: server,
			});
	} catch (error) {
		// Each keeps its own card.
		console.error("[earlier projects]", server, error);
	}
}

/** The corner's card for the first server with such projects, one at a time.
 *  `hidden` keeps the corner for a modal or a card that outranks it. */
export function EarlierProjectsCorner({
	waiting,
	hidden,
	...card
}: {
	waiting: readonly EarlierProjects[];
	hidden: boolean;
	onAnswered: (earlier: EarlierProjects) => void;
	onFailed: (server: string) => Promise<void>;
}) {
	const [progress, setProgress] = useState<Readonly<Record<string, AnswerProgress>>>({});
	const first = waiting[0];
	if (hidden || !first) return null;
	return (
		<CornerNotice>
			<EarlierProjectsCard
				key={first.server}
				earlier={first}
				progress={progress[first.server] ?? UNANSWERED}
				onProgress={(next) =>
					setProgress((before) => ({
						...before,
						[first.server]: { ...(before[first.server] ?? UNANSWERED), ...next },
					}))
				}
				{...card}
			/>
		</CornerNotice>
	);
}
