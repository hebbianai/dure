import { GitBranch } from "lucide-react";
import { Fragment } from "react";
import { ChatSystemRow } from "@/components/agents/chat/ChatSystemRow";
import type { CloudPushRequest, CloudResult } from "@/lib/agents/chat/cloudResult";
import { tAround } from "@/lib/i18n";

/** A sentence about a cloud agent's branch. The name moves to the next line
 *  whole; one wider than the line breaks only after a "/". */
function BranchSentence({ says: { branch, copy } }: { says: CloudPushRequest | CloudResult }) {
	const [before, after] = tAround(copy, "branch");
	// The mark that ends the sentence stays with the name.
	const mark = after.match(/^\S*/)?.[0] ?? "";
	return (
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
	);
}

/** Where the changes of a cloud agent's turn are. */
export function ChatCloudResult({ result, rowKey }: { result: CloudResult; rowKey: string }) {
	return (
		<ChatSystemRow
			icon={GitBranch}
			attention={!result.here}
			disclosureKey={`cloud-result:${rowKey}`}
			wraps
			line={<BranchSentence says={result} />}
		/>
	);
}

/** What Dure added to the person's message, under its bubble. */
export function ChatCloudPushRequest({ request }: { request: CloudPushRequest }) {
	return (
		<div className="flex justify-end text-[0.92em] text-muted-foreground">
			<p className="max-w-[85%] text-right text-balance">
				<BranchSentence says={request} />
			</p>
		</div>
	);
}
