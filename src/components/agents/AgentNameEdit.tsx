import { InlineNameEdit } from "@/components/common/InlineNameEdit";
import { MAX_AGENT_DISPLAY_NAME_LENGTH } from "@/lib/agents/agentDisplayName";
import { renameAgentDisplayName } from "@/lib/agents/agentDisplayNameState";
import { t } from "@/lib/i18n";

/** An Agent's title that renames it where it is shown (InlineNameEdit). What
 * it saves is the Agent's display name, through the one owner every surface
 * reads (renameAgentDisplayName), as the rename dialog does; an empty name
 * gives the automatic title back. */
export function AgentNameEdit({
	agentId,
	title,
	editing,
	onEditingChange,
}: {
	agentId: string;
	/** The title shown for the Agent (agentTitle). */
	title: string;
	editing: boolean;
	onEditingChange: (editing: boolean) => void;
}) {
	return (
		<InlineNameEdit
			name={title}
			tooltip={t("common.agentRename.tooltip")}
			label={t("common.agentRename.title")}
			maxLength={MAX_AGENT_DISPLAY_NAME_LENGTH}
			editing={editing}
			onEditingChange={onEditingChange}
			onSave={(value) => renameAgentDisplayName(agentId, value)}
		/>
	);
}
