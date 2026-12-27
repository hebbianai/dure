import { Check, Copy } from "lucide-react";
import type { ComponentProps } from "react";
import type { ExtraProps } from "react-markdown";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { IconButton } from "@/components/ui/icon-button";
import { currentLang, t } from "@/lib/i18n";
import { codeBlockText } from "@/lib/markdown/codeBlockText";
import { showCopyFailure } from "@/lib/platform/clipboardWrite";

export function CopyCodeButton({ copyText, className }: { copyText: () => string; className?: string }) {
	const { status, copy } = useCopyFeedback();
	const copyCode = async () => {
		if ((await copy(copyText())) === "failed") showCopyFailure();
	};
	return (
		<IconButton
			// UI inside a message: the window's language, not the message's.
			lang={currentLang()}
			title={t("common.copyCode")}
			className={className}
			onClick={() => void copyCode()}
		>
			{status === "copied" ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
		</IconButton>
	);
}

/** A fenced code block with a copy button at its top-right, for any
 * renderer that has the block's text. A copy confirms in place with
 * the shared check (`useCopyFeedback`); a failed write shows the shared
 * clipboard failure message.
 *
 * The button sits beside the scrolling `pre`, not in it, so it stays put while
 * a long command scrolls sideways; the plain wrapper lets the `pre`'s prose
 * margins collapse through, so the block lays out as before. The button shows
 * on hover and keyboard focus, and always where a touch pointer exists. Its
 * 10px inset centres it on a one-line block; the block's own fill, carried
 * from the button to the border and faded on its left, hides a long line
 * running beneath instead of letting its tail show past the button. */
export function CopyableCodeBlock({
	copyText,
	...props
}: ComponentProps<"pre"> & {
	/** The block's text, read when it is copied. */
	copyText?: () => string;
}) {
	return (
		<div className="group/code relative">
			<pre {...props} />
			{copyText && (
				<CopyCodeButton
					copyText={copyText}
					className="absolute top-2.5 right-2.5 bg-[var(--prose-chip)] shadow-[9px_0_0_var(--prose-chip),-8px_0_8px_var(--prose-chip)] opacity-0 transition-opacity duration-150 group-hover/code:opacity-100 hover:bg-muted focus-visible:opacity-100 any-pointer-coarse:opacity-100"
				/>
			)}
		</div>
	);
}

/** react-markdown's `pre` renderer. Inline code never reaches it. */
export function MarkdownCodeBlock({
	node,
	...props
}: ComponentProps<"pre"> & ExtraProps) {
	return (
		<CopyableCodeBlock
			{...props}
			copyText={node ? () => codeBlockText(node) : undefined}
		/>
	);
}
