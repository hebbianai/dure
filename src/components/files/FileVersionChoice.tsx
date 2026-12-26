import { Suspense, useMemo } from "react";
import { LazyCodeEditor } from "@/components/editor/LazyCodeEditor";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";

function firstDifferentLine(one: string, other: string) {
	// The editor gives back every line ending as \n.
	const [lines, others] = [one, other].map((text) => text.split(/\r?\n/));
	return lines.findIndex((line, at) => line !== others[at]) + 1 || lines.length + 1;
}

/** The file changed on disk while an unsaved edit of it was kept: both
 * versions, side by side where there is room and open at the first line that
 * differs, and the choice between them. */
export function FileVersionChoice({
	fileName,
	disk,
	edit,
	onUseDisk,
	onKeepEdit,
}: {
	fileName: string;
	disk: string;
	edit: string;
	onUseDisk: () => void;
	onKeepEdit: () => void;
}) {
	const reveal = useMemo(() => ({ id: 1, line: firstDifferentLine(disk, edit), focus: false }), [disk, edit]);
	const versions = [
		{
			title: t("panels.fileViewer.diskVersion"),
			text: disk,
			action: t("panels.fileViewer.useDiskVersion"),
			choose: onUseDisk,
		},
		{
			title: t("panels.fileViewer.editVersion"),
			text: edit,
			action: t("panels.fileViewer.keepEditVersion"),
			choose: onKeepEdit,
		},
	];
	return (
		<div className="@container flex h-full flex-col">
			<p role="status" className="shrink-0 border-b border-border/60 px-3 py-2 text-xs">
				{t("panels.fileViewer.diskChanged")}
			</p>
			<div className="grid min-h-0 flex-1 grid-rows-2 divide-y divide-border @2xl:grid-cols-2 @2xl:grid-rows-1 @2xl:divide-x @2xl:divide-y-0">
				{versions.map(({ title, text, action, choose }) => (
					<section key={title} aria-label={title} className="flex min-h-0 min-w-0 flex-col">
						<div className="flex shrink-0 flex-wrap items-center justify-between gap-2 px-3 py-1.5">
							<h3 className="text-xs font-medium">{title}</h3>
							<Button type="button" variant="outline" size="xs" onClick={choose}>
								{action}
							</Button>
						</div>
						<div className="min-h-0 flex-1 overflow-hidden">
							<Suspense fallback={null}>
								<LazyCodeEditor value={text} fileName={fileName} minimap={false} readOnly reveal={reveal} />
							</Suspense>
						</div>
					</section>
				))}
			</div>
		</div>
	);
}
