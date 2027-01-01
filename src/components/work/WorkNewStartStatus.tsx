import { DureLoader } from "@/components/ui/dure-loader";
import { WholeWords } from "@/components/ui/whole-words";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { useWorkNew } from "./useWorkNew";

export function WorkNewStarting({ startingLabel, firstLocalChatNoticeKey }: {
	startingLabel: string;
	firstLocalChatNoticeKey: ReturnType<typeof useWorkNew>["firstLocalChatNoticeKey"];
}) {
	return (
		<div
			role="status"
			data-slot="work-new-starting"
			className="mt-2 flex items-start gap-2 px-1 text-meta text-muted-foreground"
		>
			<DureLoader
				decorative
				className="mt-0.5 shrink-0 text-muted-foreground"
			/>
			<span className="min-w-0">
				<WholeWords text={startingLabel} />
				{firstLocalChatNoticeKey && (
					<span className="block">
						<WholeWords text={t(firstLocalChatNoticeKey)} />
					</span>
				)}
			</span>
		</div>
	);
}

export function WorkNewCheckWarning({ disabled, retry, settings }: {
	disabled: boolean;
	retry(): void;
	settings(): void;
}) {
	return (
		<div role="status" className="mb-2 flex flex-col gap-1 px-1 text-meta text-foreground">
			<p className="text-status-warn">{t("work.new.checksIncomplete")}</p>
			<div className="flex flex-wrap gap-2">
				<Button type="button" variant="outline" size="sm" disabled={disabled} onClick={retry}>
					{t("common.retry")}
				</Button>
				<Button type="button" variant="outline" size="sm" onClick={settings}>
					{t("work.new.runSettings")}
				</Button>
			</div>
		</div>
	);
}
