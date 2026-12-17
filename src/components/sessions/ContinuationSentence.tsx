import { t, tAround } from "@/lib/i18n";

/** "This conversation continues in <name>.", and the name is the way there:
 * said once and whole. It is inline text, not a button box, so a long name
 * breaks between words like the rest of the sentence and keeps its period. It
 * is always underlined: its colour alone sets it apart from the muted line by
 * too little in the dark theme. */
export function ContinuationSentence({
	name,
	onShow,
}: {
	name: string;
	onShow: () => void;
}) {
	const [before, after] = tAround("terminal.recovery.continuesBody", "name");
	return (
		<span className="min-w-0 [overflow-wrap:anywhere]">
			{before}
			<span
				role="button"
				tabIndex={0}
				aria-label={t("terminal.recovery.showAgent", { name })}
				className="cursor-pointer rounded-sm text-foreground underline underline-offset-2 outline-none box-decoration-clone focus-visible:ring-2 focus-visible:ring-ring/50"
				onClick={onShow}
				onKeyDown={(event) => {
					if (event.key !== "Enter" && event.key !== " ") return;
					event.preventDefault();
					onShow();
				}}
			>
				{name}
			</span>
			{after}
		</span>
	);
}
