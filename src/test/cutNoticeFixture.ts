/** Dure's notice of a cut turn that gives `message` again, as the backend
 * writes it for the agent (`dure_app::cut_notice_with_messages`, #3633). */
export const cutNoticeWith = (message: string): string =>
	`Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on the message that started it, so here it is again:\n\n${message}\n\nIf you had begun on it, check what already happened before you repeat a step that changes something.`;

/** The same of a turn that held more than one message. */
export const cutNoticeWithAll = (messages: readonly string[]): string =>
	`Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on the messages of that turn, so here they are again:\n\n${messages.join("\n\nThe message sent after it:\n\n")}\n\nIf you had begun on them, check what already happened before you repeat a step that changes something.`;
