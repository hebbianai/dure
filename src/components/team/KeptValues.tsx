import type { ServerProject } from "@/lib/team/direct/serverSecret";
import { useEffect, useReducer, useState } from "react";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { t } from "@/lib/i18n";
import { projectName } from "@/lib/team/projectDecisions";
import type { ConversationKey, KeptChoices, KeptValue, SecretTarget, TeamOutcome, TeamSecretActions } from "@/lib/team/teamModel";
import { formatRelativeAge } from "@/lib/ui/relativeAge";

/** What is kept for the project of the agent asked about, and a way to read it
 * again; `undefined` until it is read and where nothing can be kept. */
export function useKeptChoices(
	secrets: Pick<TeamSecretActions, "kept"> | undefined,
	conversation: ConversationKey,
	target: SecretTarget,
): [KeptChoices, () => void] {
	const [choices, setChoices] = useState<KeptChoices>();
	const [reads, again] = useReducer((n: number) => n + 1, 0);
	const { seq, agentId } = { seq: undefined, agentId: undefined, ...target };
	useEffect(() => {
		if (!secrets?.kept) return;
		let current = true;
		const asked = seq === undefined ? { agentId: agentId ?? "" } : { seq };
		void secrets.kept(conversation, asked).then((read) => { if (current) setChoices(read); }, () => {});
		return () => { current = false; };
	}, [secrets, conversation, seq, agentId, reads]);
	return [choices, again];
}

/** A give that failed for the kept value itself, which the form says. */
export const keptFailed = (outcome: TeamOutcome) =>
	!outcome.taken && outcome.notice.reason.startsWith("hosting.kept_");

/** Who asks, for which project and on which computer. */
export function KeptAsker({ agent, choices, server }: { agent: string; choices: KeptChoices; server?: ServerProject }) {
	if (server) return (
		<p className="m-0 [overflow-wrap:anywhere]">
			<bdi>{agent}</bdi> · <bdi>{server.computer}</bdi> · <bdi>{server.project}</bdi>
		</p>
	);
	if (!choices?.taken) return null;
	return (
		<p className="m-0 [overflow-wrap:anywhere]">
			{[agent, projectName(choices.project), t("common.backend.thisComputer")].join(" · ")}
		</p>
	);
}

export function lastGiven({ lastGiven: given }: KeptValue): string {
	return given ? t("team.secret.lastGiven", { ago: formatRelativeAge(given.atMs), agent: given.agent }) : t("team.secret.neverGiven");
}

/** The kept values of the project by the person's labels, and typing one. */
export function KeptPicker({ id: control, values, chosen, typing, off, choose }: {
	id?: string;
	values: readonly KeptValue[];
	chosen?: KeptValue;
	typing: boolean;
	off: boolean;
	choose: (id: string | undefined) => void;
}) {
	return (
		<>
			<SelectField
				id={control}
				value={chosen?.id ?? ""}
				disabled={off}
				display={chosen?.label ?? t(typing ? "team.secret.typeInstead" : "team.secret.chooseOrType")}
				onValueChange={(id) => choose(id || undefined)}
			>
				{values.map(({ id, label }) => <SelectOption key={id} value={id}>{label}</SelectOption>)}
				<SelectOption value="">{t("team.secret.typeInstead")}</SelectOption>
			</SelectField>
			{chosen && <p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">{lastGiven(chosen)}</p>}
		</>
	);
}
