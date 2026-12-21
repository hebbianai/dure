import { SquarePen } from "lucide-react";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutLabels } from "@/lib/settings/shortcutBindings";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { cn } from "@/lib/utils";
import { useWorkNew } from "./useWorkNew";

export function WorkNewRow() {
	const { open, show } = useWorkNew(false);
	const draft = useComposerDrafts((state) => draftAt(state, NEW_AGENT_DRAFT));
	const shortcut = useShortcutKeys("quick-dispatch");
	return (
		<button
			type="button"
			aria-current={open || undefined}
			onClick={() => show()}
			className={cn(
				"mx-1.5 mb-1 flex shrink-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs",
				open ? "bg-glass-tint-selected" : "hover:bg-glass-tint-hover",
			)}
		>
			<SquarePen aria-hidden="true" className="size-3.5" />
			<span className="flex-1">{t("work.new.title")}</span>
			<span className="text-meta text-muted-foreground">
				{draft.body || draft.files.length
					? t("work.new.draft")
					: formatShortcutLabels(shortcut)}
			</span>
		</button>
	);
}
