import { Suspense } from "react";
import { LazyCodeEditor } from "@/components/editor/LazyCodeEditor";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";

/** The file changed on disk while an unsaved edit of it was kept: both
 * versions, side by side where there is room, and the choice between them. */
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
								<LazyCodeEditor value={text} fileName={fileName} minimap={false} readOnly />
							</Suspense>
						</div>
					</section>
				))}
			</div>
		</div>
	);
}
