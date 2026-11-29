import type { MouseEventHandler } from "react";
import { SessionStatusBadge } from "@/components/sessions/SessionListRow";
import {
	type ProgramStatusNotice,
	type ProgramStatusNoticeKind,
	programStatusNotice,
} from "@/lib/agents/programStatus";
import { programStatusAppLabel } from "@/lib/agents/providerCatalog";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";

function noticeLabel(kind: ProgramStatusNoticeKind): string {
	switch (kind) {
		case "permission":
			return t("agents.programStatus.permission");
		case "question":
			return t("agents.programStatus.question");
		case "auth":
			return t("agents.programStatus.auth");
		case "blocked":
			return t("agents.programStatus.blocked");
		case "error":
			return t("agents.programStatus.error");
	}
}

/** Program text never appears without saying who wrote it, so a status a
 * program prints cannot pass for Dure's own guidance. The author reads by
 * its provider's name when the provider table knows its token. */
function noticeDescription({ app: token, message }: ProgramStatusNotice): string {
	const app = token === undefined ? undefined : programStatusAppLabel(token);
	if (message === undefined) {
		return app
			? t("agents.programStatus.reportedBy", { app })
			: t("agents.programStatus.reportedByProgram");
	}
	return app
		? t("agents.programStatus.messageFromApp", { app, message })
		: t("agents.programStatus.messageFromProgram", { message });
}

/** One program report, always with its author. */
export function ProgramStatusNoticeBadge({
	notice,
	onClick,
}: {
	notice: ProgramStatusNotice;
	onClick?: MouseEventHandler<HTMLButtonElement>;
}) {
	return (
		<SessionStatusBadge
			status={noticeLabel(notice.kind)}
			tone={notice.kind === "error" ? "danger" : "attention"}
			description={noticeDescription(notice)}
			onClick={onClick}
		/>
	);
}

/** What the program in this terminal says it needs, beside the Host-owned
 * agent glyph. The badge is the program's own report. The Host turns it into
 * attention only for a dialog no provider report covers that outlasts its
 * grace (`input_required` with the reason `terminal_dialog`), and that wait,
 * not this badge, is what lists and notifications read. The same wait also
 * stands for a provider's confirmation after its sign-in, which the program
 * reports as idle, so no badge shows beside that wait. The next-up list
 * repeats the program's words only on a row Host attention already put there
 * (NextUpChip). The Spaces row and heading rollup repeat a waiting report,
 * attributed, so a pane out of sight can be noticed while the app is in use
 * (#408). */
export function ProgramStatusBadge({
	runtime,
}: {
	runtime: HmuxAgentRuntimeState | undefined;
}) {
	const notice =
		runtime?.lifecycle === "running"
			? programStatusNotice(runtime.programStatus)
			: undefined;
	return notice ? <ProgramStatusNoticeBadge notice={notice} /> : null;
}
