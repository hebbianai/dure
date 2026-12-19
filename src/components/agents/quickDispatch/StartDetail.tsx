import { WholeWords } from "@/components/ui/whole-words";
import type { QuickDispatchStart } from "@/lib/agents/quickDispatch/quickDispatchNotice";
import { type StartDownload, startDetail } from "@/lib/agents/quickDispatch/startWait";
import { t } from "@/lib/i18n";

const megabytes = (bytes: number) => Math.round(bytes / 1024 ** 2);

/** What takes a start long, beside the words about it in the line and in the
 *  agent list. The numbers move on screen only: a screen reader hears that a
 *  download began, and its end with the start's. */
export function StartDetail({
	start,
	download,
	className,
}: {
	start: QuickDispatchStart;
	download?: StartDownload | null;
	className: string;
}) {
	const detail = startDetail(start, download);
	if (detail === null) return null;
	return (
		<span className={className}>
			<WholeWords text={detail} />
			{download?.totalBytes !== undefined && (
				<span aria-hidden className="block tabular-nums">
					{t("agents.quickDispatch.progress.downloaded", {
						received: megabytes(download.receivedBytes),
						total: megabytes(download.totalBytes),
					})}
				</span>
			)}
		</span>
	);
}
