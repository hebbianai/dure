import { Suspense, useMemo } from "react";
import { LazyCodeEditor } from "@/components/editor/LazyCodeEditor";
import { Button } from "@/components/ui/button";
import { lineDifferences } from "@/lib/files/lineDifferences";
import { t } from "@/lib/i18n";
import { markedLines } from "@/lib/scm/diff/diffReviewExtensions";

/** The file changed on disk while an unsaved edit of it was kept: both
 * versions, side by side where there is room, with the lines that differ marked
 * and open at the first of them, and the choice between the two. */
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
	const { reveal, diskMarks, editMarks } = useMemo(() => {
		const { one, other } = lineDifferences(disk, edit);
		const line = Math.min(one[0] ?? Infinity, other[0] ?? Infinity);
		return {
			reveal: { id: 1, line: Number.isFinite(line) ? line : 1, focus: false },
			diskMarks: markedLines("del", one),
			editMarks: markedLines("add", other),
		};
	}, [disk, edit]);
	const versions = [
		{
			title: t("panels.fileViewer.diskVersion"),
			text: disk,
			marks: diskMarks,
			action: t("panels.fileViewer.useDiskVersion"),
			choose: onUseDisk,
		},
		{
			title: t("panels.fileViewer.editVersion"),
			text: edit,
			marks: editMarks,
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
				{versions.map(({ title, text, marks, action, choose }) => (
					<section key={title} aria-label={title} className="flex min-h-0 min-w-0 flex-col">
						<div className="flex shrink-0 flex-wrap items-center justify-between gap-2 px-3 py-1.5">
							<h3 className="text-xs font-medium">{title}</h3>
							<Button type="button" variant="outline" size="xs" onClick={choose}>
								{action}
							</Button>
						</div>
						<div className="min-h-0 flex-1 overflow-hidden">
							<Suspense fallback={null}>
								<LazyCodeEditor
									value={text}
									fileName={fileName}
									minimap={false}
									readOnly
									reveal={reveal}
									extraExtensions={marks}
								/>
							</Suspense>
						</div>
					</section>
				))}
			</div>
		</div>
	);
}
