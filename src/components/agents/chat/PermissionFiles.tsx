import { Fragment } from "react";
import type { PendingPermissionFiles } from "@/lib/agents/chat/agentPendingPresentation";
import { t } from "@/lib/i18n";

type PermissionFile = PendingPermissionFiles["outside"][number];

function changeLabel(file: PermissionFile): string {
	if (file.movedTo) return t("agents.chat.files.move");
	switch (file.change) {
		case "add":
			return t("agents.chat.files.add");
		case "delete":
			return t("agents.chat.files.delete");
		default:
			return t("agents.chat.files.update");
	}
}

/** A path, whole. It breaks after a folder where it needs more than a line,
 * and its folders keep their order whatever letters they are written in. */
function FilePath({ path }: { path: string }) {
	const folders = path.split("/");
	return (
		<code
			dir="ltr"
			data-selectable
			className="min-w-0 whitespace-pre-wrap font-mono text-[11px] text-foreground [overflow-wrap:anywhere]"
		>
			{folders.map((name, index) => (
				<Fragment key={`${index}:${name}`}>
					<bdi>{name}</bdi>
					{index < folders.length - 1 && "/"}
					{index > 0 && index < folders.length - 1 && <wbr />}
				</Fragment>
			))}
		</code>
	);
}

function Place({ label, path }: { label: string; path?: string }) {
	return path ? (
		<span className="text-muted-foreground">
			{label} <FilePath path={path} />
		</span>
	) : null;
}

function FileRows({
	files,
	more,
}: {
	files: readonly PermissionFile[];
	more: number;
}) {
	return (
		<ul className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-2 gap-y-1">
			{files.map((file, index) => (
				<li
					key={`${index}:${file.path}`}
					className="col-span-2 grid grid-cols-subgrid items-baseline leading-4"
				>
					<span className="text-muted-foreground">{changeLabel(file)}</span>
					<span className="flex min-w-0 flex-col">
						<FilePath path={file.path} />
						<Place
							label={t("agents.chat.files.actualLocation")}
							path={file.target}
						/>
						<Place
							label={t("agents.chat.files.newLocation")}
							path={file.movedTo}
						/>
						<Place
							label={t("agents.chat.files.actualLocation")}
							path={file.movedToTarget}
						/>
					</span>
				</li>
			))}
			{more > 0 && (
				<li className="col-span-2 leading-4 text-muted-foreground">
					{t("agents.chat.files.more", { count: more })}
				</li>
			)}
		</ul>
	);
}

/** The files a request changes. Those outside the workspace come first, under
 * words of their own: they are why it asks. */
export function PermissionFiles({ files }: { files: PendingPermissionFiles }) {
	const { outside, inside, moreOutside, moreInside } = files;
	const someOutside = outside.length + moreOutside > 0;
	const someInside = inside.length + moreInside > 0;
	if (!someOutside && !someInside)
		return (
			<p className="mt-1 leading-4 text-muted-foreground">
				{t("agents.chat.files.unknown")}
			</p>
		);
	return (
		<div className="mt-1.5 space-y-2">
			{someOutside && (
				<div className="space-y-1">
					<p className="font-medium text-foreground">
						{t("agents.chat.files.outside")}
					</p>
					<FileRows files={outside} more={moreOutside} />
				</div>
			)}
			{someInside && (
				<div className="space-y-1">
					{someOutside && (
						<p className="text-muted-foreground">
							{t("agents.chat.files.inside")}
						</p>
					)}
					<FileRows files={inside} more={moreInside} />
				</div>
			)}
		</div>
	);
}
