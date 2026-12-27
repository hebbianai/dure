import { GitBranch } from "lucide-react";
import { Fragment } from "react";
import { ChatSystemRow } from "@/components/agents/chat/ChatSystemRow";
import type { CloudPushRequest, CloudResult } from "@/lib/agents/chat/cloudResult";
import { tAround } from "@/lib/i18n";

/** What a cloud agent was asked to do with its changes, or where they are, by
 *  the branch that holds them. The branch name moves to the
 *  next line whole; one wider than the line breaks only after a "/". */
export function ChatCloudBranch({
	says: { branch, copy },
	attention = false,
	rowKey,
}: {
	says: CloudPushRequest | CloudResult;
	attention?: boolean;
	rowKey: string;
}) {
	const [before, after] = tAround(copy, "branch");
	// The mark that ends the sentence stays with the name.
	const mark = after.match(/^\S*/)?.[0] ?? "";
	return (
		<ChatSystemRow
			icon={GitBranch}
			attention={attention}
			disclosureKey={`cloud-branch:${rowKey}`}
			wraps
			line={
				<span data-selectable className="min-w-0 break-words">
					{before}
					<span className="inline-block max-w-full">
						{`${branch}${mark}`.split(/(?<=\/)/).map((part, at) => (
							// The parts never move: their place is their identity.
							<Fragment key={at}>
								{at > 0 && <wbr />}
								<span className="whitespace-nowrap">{part}</span>
							</Fragment>
						))}
					</span>
					{after.slice(mark.length)}
				</span>
			}
		/>
	);
}
