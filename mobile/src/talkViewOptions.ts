/** What a conversation with an agent (`talkView.ts`) is given. */

import type { CopyText } from "./chatCodeBlock";
import type { ImageCache } from "./chatImages";
import type { Launch } from "./homeListing";
import type { PersonalCommand, PersonalOutcome, PersonalQuery, PersonalTalk } from "./personalCommands";
import type { Draft, Kept } from "./personalKept";
import type { SecretPort } from "./secretCards";
import type { TalkFilesOptions } from "./talkFiles";
import type { QuestionDraft, Unanswered } from "./talkQuestion";

export interface TalkViewOptions {
	/** The conversation, as the list had it when it was opened. */
	readonly row: PersonalTalk["row"];
	/** What the person calls the computer that keeps it. */
	readonly computer: string;
	/** Whether files go with an answer, and open from a message: not yet on a
	 *  server's conversation. */
	readonly files?: boolean;
	readonly secrets?: SecretPort;
	readonly query: (query: PersonalQuery) => Promise<PersonalOutcome>;
	readonly command: (command: PersonalCommand) => Promise<PersonalOutcome>;
	/** What was read of it last, from before. */
	readonly kept?: Kept;
	readonly keep: (kept: Kept) => void;
	/** What the person left in the field, kept while the conversation is closed. */
	readonly draft: { readonly read: () => Draft | undefined; readonly write: (draft: Draft) => void };
	/** What a code block's copy button calls. */
	readonly copyText: CopyText;
	/** Shows a file in the phone's own viewer. */
	readonly showFile: TalkFilesOptions["show"];
	/** Where the pictures seen are kept, past this conversation's screen. */
	readonly pictures?: ImageCache;
	/** How a picture shown large takes the platform's Back. */
	readonly holdBack?: (close: () => void) => () => void;
	readonly now?: () => number;
	/** Names an answer (`actionId.newActionId`). */
	readonly answerId?: () => string;
	/** Why an agent's question isn't answered here with its choices or
	 * fields now; none where its computer takes them. Asked again on `asked`. */
	readonly unanswered?: () => Unanswered | undefined;
	/** What its computer says of a message beyond what each does (`messageFeatures.ts`). Asked again on `asked`. */
	readonly reads?: () => readonly string[] | undefined;
	/** What the person did on its questions' cards, kept past this screen. */
	readonly questionDrafts?: Map<number, QuestionDraft>;
	/** The account Dure chose for the agent, said under the message that started it. */
	readonly launch?: Launch;
	/** What the agent asks the person now, drawn above the box (#3113), or
	 * nothing. Asked again on `asked`. */
	readonly asks?: () => HTMLElement | undefined;
	/** Whether that asks about the changes of the agent's last turn, whose
	 * answer then leaves out its own line about them (`withoutUnpushed`). */
	readonly changesAsked?: () => boolean;
	/** Resolve the agent's terminal from the current listing, including at tap time. */
	readonly terminal?: () => (() => void) | undefined;
}
