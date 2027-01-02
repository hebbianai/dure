import { GitBranch } from "lucide-react";
import { createContext, Fragment, useContext } from "react";
import { ChatSystemRow } from "@/components/agents/chat/ChatSystemRow";
import { FilePath } from "@/components/common/FilePath";
import { Button } from "@/components/ui/button";
import type {
	CloudChangesWaiting,
	CloudPushRequest,
	CloudResult,
} from "@/lib/agents/chat/cloudResult";
import { t, tAround } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { splitAfter } from "@/lib/ui/splitAfter";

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
				{splitAfter(`${branch}${mark}`, "/").map((part, at) => (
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
			attention={!result.here || !!result.warning}
			disclosureKey={`cloud-result:${rowKey}`}
			wraps
			line={
				<span className="min-w-0">
					<BranchSentence says={result} />
					{result.warning && (
						<span data-selectable className="mt-1 block break-words text-foreground">
							{result.warning}
						</span>
					)}
				</span>
			}
		/>
	);
}

/** What Dure added to the person's message, under its bubble. */
export function ChatCloudPushRequest({ request }: { request: CloudPushRequest }) {
	return (
		<div className="flex justify-end text-[0.92em] text-muted-foreground">
			<p
				className="max-w-[85%] text-right text-balance"
				title={
					request.allowed
						? t("agents.chat.cloudPush.allowedWhere", { setting: t("settings.cloudPush.title") })
						: undefined
				}
			>
				<BranchSentence says={request} />
			</p>
		</div>
	);
}

/** The answers to whether to bring the changes here (`useCloudQuestion`). */
export interface ChatCloudQuestion {
	/** The row it stands on. */
	readonly itemId: string;
	/** No message can be sent now. */
	readonly disabled: boolean;
	/** Always is being kept: every answer waits. */
	readonly saving: boolean;
	readonly bring: () => void;
	/** Also from now on, for one repository; none where the yes can't be kept. */
	readonly always?: { readonly repository: string; readonly run: () => void };
	readonly notNow: () => void;
}

export const ChatCloudQuestionContext = createContext<ChatCloudQuestion | null>(null);

/** Names the repository that the lasting yes is for, whole after its "/". */
function AlwaysFor({ repository }: { repository: string }) {
	const [before, after] = tAround("agents.chat.cloudQuestion.always", "repository");
	return (
		<span>
			{before}
			<FilePath path={repository} className="font-sans text-[1em] text-inherit" />
			{after}
		</span>
	);
}

/** The changes that a turn left in the cloud: the question whether to bring
 *  them here while it is open, and just where they are after. */
export function ChatCloudChanges({
	waiting,
	itemId,
	rowKey,
}: {
	waiting: CloudChangesWaiting;
	itemId: string;
	rowKey: string;
}) {
	const open = useContext(ChatCloudQuestionContext);
	const question = open?.itemId === itemId ? open : null;
	const answers = question && [
		{ copy: "agents.chat.cloudQuestion.bring", run: question.bring, sends: true } as const,
		{ copy: "agents.chat.cloudQuestion.always", run: question.always?.run, sends: true } as const,
		{ copy: "agents.chat.cloudQuestion.notNow", run: question.notNow, sends: false } as const,
	];
	return (
		<ChatSystemRow
			icon={GitBranch}
			attention={question !== null}
			disclosureKey={`cloud-changes:${rowKey}`}
			wraps
			line={
				<span data-selectable className="min-w-0 break-words">
					{t(question ? waiting.copy : "agents.chat.cloudQuestion.stays")}
					{answers && (
						<span className="mt-1.5 flex flex-wrap items-center gap-1.5">
							{answers.map(
								({ copy, run, sends }) =>
									run && (
										<Button
											key={copy}
											type="button"
											size="xs"
											variant="outline"
											wrap
											className={CHAT_QUIET_ACTION}
											disabled={question.saving || (sends && question.disabled)}
											onClick={run}
										>
											{copy === "agents.chat.cloudQuestion.always" && question.always ? (
												<AlwaysFor repository={question.always.repository} />
											) : (
												t(copy)
											)}
										</Button>
									),
							)}
						</span>
					)}
				</span>
			}
		/>
	);
}
