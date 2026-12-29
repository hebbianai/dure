import { WaitBar } from "@/components/team/WaitBar";
import { t } from "@/lib/i18n";
import { clockTime } from "@/lib/ui/moment";

export function WorkDigest({ count, dueAtMs, indented }: {
	count: number;
	dueAtMs: number;
	indented?: boolean;
}) {
	if (!count) return null;
	return (
		<WaitBar tone="quiet" slot="work-digest" indented={indented}>
			<span role="status" className="text-pretty">
				{t(count === 1 ? "work.conversation.digestOne" : "work.conversation.digest", {
					count,
					time: clockTime(dueAtMs),
				})}
			</span>
		</WaitBar>
	);
}
