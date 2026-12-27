import { CodeXml, Eye } from "lucide-react";
import { type ComponentProps, useMemo, useState } from "react";
import { CopyCodeButton, MarkdownCodeBlock } from "@/components/common/MarkdownCodeBlock";
import { IconButton } from "@/components/ui/icon-button";
import { markdownSvg } from "@/lib/files/markdownSvg";
import { t } from "@/lib/i18n";
import { codeBlockText } from "@/lib/markdown/codeBlockText";

/** The file editor replaces rendered Markdown while typing. Check the
 * current draft only on return to Preview, never on each keystroke. */
export function MarkdownFileCodeBlock({ node, ...props }: ComponentProps<typeof MarkdownCodeBlock>) {
	const code = node?.children[0];
	const classes = code?.type === "element" && code.tagName === "code" && code.properties.className;
	const source = node && Array.isArray(classes) && classes.includes("language-svg") ? codeBlockText(node) : "";
	const diagram = useMemo(() => source ? markdownSvg(source) : undefined, [source]);
	const [sourceMode, setSourceMode] = useState(false);
	const [loadedWidth, setLoadedWidth] = useState(0);
	if (!diagram) return <MarkdownCodeBlock node={node} {...props} />;

	return (
		<div className="my-[1em] overflow-hidden rounded-lg border border-border bg-[var(--prose-chip)]">
			<div className="flex justify-end gap-0.5 px-1.5 py-1">
				<IconButton
					title={sourceMode ? t("common.preview") : t("panels.fileViewer.showSource")}
					onClick={() => setSourceMode((value) => !value)}
				>
					{sourceMode ? <Eye /> : <CodeXml />}
				</IconButton>
				<CopyCodeButton copyText={() => source} />
			</div>
			{sourceMode ? (
				<pre {...props} className="svg-source" />
			) : (
				<div className="overflow-x-auto bg-white p-3">
					<img
						className="mx-auto h-auto max-w-full object-contain [color-scheme:light]"
						src={diagram.src}
						width={diagram.width}
						// Smaller than half its own size its words are hard to read: it scrolls, as wide code does.
						style={{ minWidth: (diagram.width ?? loadedWidth) / 2 }}
						onLoad={(event) => setLoadedWidth(event.currentTarget.naturalWidth)}
						alt={diagram.title || t("agents.chat.image.label")}
					/>
				</div>
			)}
		</div>
	);
}
