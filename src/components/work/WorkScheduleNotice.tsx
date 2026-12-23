import { useState } from "react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { nativeAgentInputFailure, presentNativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import { t } from "@/lib/i18n";
import { useScheduleNotice } from "@/lib/work/scheduleNotice";
import type { Agent } from "@/types";

export function WorkScheduleNotice({ agent, name }: { agent?: Agent; name: string }) {
	const notice = useScheduleNotice(agent, name);
	return notice && <ScheduleWarning key={notice.owner} notice={notice} />;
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
