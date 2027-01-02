import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";

/** Above a composer that has its text back: why the cloud was not given it,
 * in one quiet sentence, and the button that sends it as it stands. Without
 * `onSendAnyway` the draft is no longer what was refused. */
export function ChatPrivateRefusal({
	message,
	disabled,
	onSendAnyway,
}: {
	message: string;
	disabled?: boolean;
	onSendAnyway?: () => void;
}) {
	return (
		<div
			data-slot="private-refusal"
			className="mb-2 flex flex-wrap items-center gap-2 px-1 text-[0.92em]"
		>
			<p role="status" className="m-0 min-w-0 flex-[1_1_16rem] text-status-warn [overflow-wrap:anywhere]">
				{message}
			</p>
			{onSendAnyway && (
				<Button
					type="button"
					size="xs"
					variant="outline"
					wrap
					className={CHAT_QUIET_ACTION}
					disabled={disabled}
					onClick={onSendAnyway}
				>
					{t("work.cloud.sendAnyway")}
				</Button>
			)}
		</div>
	);
}
