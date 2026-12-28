import { useState } from "react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { GoOnByItself } from "@/components/agents/chat/ChatGoOnByItself";
import { nativeAgentInputFailure, presentNativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import { t } from "@/lib/i18n";
import { stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import { useProviderMoveNotice, useScheduleNotice } from "@/lib/work/scheduleNotice";
import { type Agent, PROVIDERS } from "@/types";

export function WorkScheduleNotice({ agent, name }: { agent?: Agent; name: string }) {
	const notice = useScheduleNotice(agent, name);
	const moved = useProviderMoveNotice(agent);
	if (moved) return <ProviderMoveLine key={moved.move.ownerKey} moved={moved} />;
	return notice && <ScheduleWarning key={notice.owner} notice={notice} />;
}

/** A terminal agent went on with another provider (#2857), in the words of a
 * Chat's own line. */
function ProviderMoveLine({ moved: { move, profile, dismiss } }: { moved: NonNullable<ReturnType<typeof useProviderMoveNotice>> }) {
	return (
		<Alert tone="neutral" surface="strip" role="status" className="shrink-0 px-3 py-2 text-meta text-muted-foreground"
			dismiss={{ label: t("common.close"), onClick: dismiss }}>
			{t(stoppedAtLimit(move.stoppedBy) ? "agents.chat.notice.providerMove.limit" : "agents.chat.notice.providerMove.other",
				{ provider: PROVIDERS[move.to].label })}
			<GoOnByItself list="terminalsGoOnWith" backendProfileId={profile} from={move.from} to={move.to}
				stoppedBy={move.stoppedBy} executionProfile={move.executionProfile} />
		</Alert>
	);
}

function ScheduleWarning({ notice }: { notice: NonNullable<ReturnType<typeof useScheduleNotice>> }) {
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState("");
	async function retry() {
		setBusy(true);
		setError("");
		try {
			await notice.retry();
			notice.dismiss();
		} catch (cause) {
			const failure = nativeAgentInputFailure(cause);
			const { message } = presentNativeAgentInputFailure(failure);
			setError(message === failure.code ? t("agents.nativeChat.error.refused") : message);
		} finally {
			setBusy(false);
		}
	}
	return (
		<Alert tone="warn" surface="strip" role="status" className="shrink-0 px-3 py-2 text-meta"
			dismiss={busy ? undefined : { label: t("common.close"), onClick: notice.dismiss }}>
			<div className="flex flex-wrap items-center gap-2">
				<span className="min-w-32 flex-1">{notice.message}</span>
				<Button size="xs" variant="outline" className="text-meta" disabled={busy} aria-busy={busy} onClick={() => void retry()}>
					{t("work.scheduleNotice.retry")}
				</Button>
			</div>
			{error && <p role="alert" className="mt-1 text-destructive">{error}</p>}
		</Alert>
	);
}
