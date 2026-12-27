import { FolderKey } from "lucide-react";
import { Fragment, useId, useState } from "react";
import { followTrust } from "@/components/agents/FolderQuestionCard";
import { CornerNotice } from "@/components/common/CornerNotice";
import { FilePath } from "@/components/common/FilePath";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { folderTrustNames, goOnWhereTrusted } from "@/lib/agents/folderQuestions";
import { t } from "@/lib/i18n";
import { type FolderQuestion, trustServerProjects } from "@/lib/ipc/dureFolderQuestions";
import { asRecord } from "@/lib/payloadGuards";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { goesByOtherApp, phoneServers, unpinnedServerLine } from "@/lib/settings/serverPhones";
import type { EarlierProjects } from "@/lib/spaces/earlierProjects";
import { showErrorToast } from "@/lib/toast";
import { visiblePath } from "@/lib/ui/visibleText";
import { cn } from "@/lib/utils";
import { useStore } from "@/store";

function refusalLine(error: unknown, server: string): string {
	const late = asRecord(error)?.code === "folder_trust_answer_expired";
	return (
		unpinnedServerLine(error, server) ??
		t(late ? "agents.earlierProjects.lateAnswer" : "agents.earlierProjects.failed", { server })
	);
}

/** The corner card that asks once, for one server, which of the projects the
 *  person added there before they trust (#4448). As on the card of a waiting
 *  start, it never takes the focus, Don't trust comes before Trust, and a press
 *  that began while the card was new answers nothing.
 *
 *  A server can go by the Dure app on another computer. The card then says so and
 *  offers to replace it, as a question of its own under the same guards. */
function EarlierProjectsCard({
	earlier: { server, projects },
	questions,
	onAnswered,
	onFailed,
}: {
	earlier: EarlierProjects;
	/** The starts that wait for the person's answer about a folder. */
	questions: readonly FolderQuestion[];
	onAnswered: (server: string) => void;
	/** What the server recorded of the answer isn't known: it is read again. */
	onFailed: (server: string) => Promise<void>;
}) {
	const hosts = useStore((state) => state.sshHosts);
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	const name =
		phoneServers(profiles, hosts).find(({ profileId }) => profileId === server)?.name ?? server;
	const [leftOut, setLeftOut] = useState<ReadonlySet<string>>(new Set());
	const [busy, setBusy] = useState(false);
	const [taken, setTaken] = useState(false);
	const { answers, pressHandlers } = useHeldAnswers(undefined, taken);
	const titleId = useId();
	const effectId = useId();
	const chosen = projects.filter(({ id }) => !leftOut.has(id));
	const count = projects.length;
	const trust = async (replace: boolean) => {
		setBusy(true);
		try {
			await trustServerProjects(
				server,
				chosen.map(({ path }) => path),
				replace,
			);
			onAnswered(server);
			for (const { question, outcome } of await goOnWhereTrusted(server, questions))
				followTrust(outcome, {
					provider: folderTrustNames(question, []).provider,
					folder: visiblePath(question.folder),
					agent: question.agentName,
					profile: server,
				});
		} catch (error) {
			if (goesByOtherApp(error)) return setTaken(true);
			console.error("[earlier projects]", server, error);
			setTaken(false);
			showErrorToast(refusalLine(error, name));
			await onFailed(server).catch((cause) => console.error("[earlier projects]", server, cause));
		} finally {
			setBusy(false);
		}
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
			<ul className="mt-3 max-h-56 overflow-y-auto rounded-md bg-muted px-2.5 py-1">
				{projects.map(({ id, name: project, path }) => (
					<li key={id}>
						<label className="flex items-start gap-2 py-1.5">
							<input
								type="checkbox"
								className="mt-0.5 shrink-0"
								checked={!leftOut.has(id)}
								disabled={busy || taken}
								onChange={({ target: { checked } }) =>
									setLeftOut((before) => {
										const after = new Set(before);
										if (checked) after.delete(id);
										else after.add(id);
										return after;
									})
								}
							/>
							<span className="min-w-0 flex-1">
								<span className="block text-sm break-words">{project}</span>
								<FilePath
									path={visiblePath(path)}
									className="text-xs leading-4 text-muted-foreground"
								/>
							</span>
						</label>
					</li>
				))}
			</ul>
			<p
				id={effectId}
				className={cn("mt-3 text-sm", taken ? "text-status-warn" : "text-muted-foreground")}
			>
				<KeepWhole
					text={
						taken
							? t("settings.mobile.answers.otherAppReplace", { server: name })
							: t("agents.earlierProjects.effect", { server: name })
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
								if (answers(click)) setTaken(false);
							}}
						>
							{t("common.cancel")}
						</Button>
						<Button
							type="button"
							size="sm"
							variant="outline"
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
								if (answers(click)) onAnswered(server);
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
							{chosen.length === count
								? t("agents.folderTrust.trust")
								: t("agents.earlierProjects.trustSome", { count: chosen.length })}
						</Button>
					</Fragment>
				)}
			</div>
		</section>
	);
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
	questions: readonly FolderQuestion[];
	onAnswered: (server: string) => void;
	onFailed: (server: string) => Promise<void>;
}) {
	const first = waiting[0];
	if (hidden || !first) return null;
	return (
		<CornerNotice>
			<EarlierProjectsCard key={first.server} earlier={first} {...card} />
		</CornerNotice>
	);
}
