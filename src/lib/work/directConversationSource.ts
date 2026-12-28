// What a backend's workspace does for the person's conversations with its
// agents (#2651): Work's screen keeps it while a conversation shows, and the
// quick message box (#3098) while it writes into one.
import { showReceivedFile } from "@/lib/files/receivedFile";
import { channelsActions } from "@/lib/team/client/channelsSource";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import type { WorkspaceFiles } from "@/lib/team/client/workspaceFiles";
import type { TeamChannelsActions } from "@/lib/team/teamModel";

/** The actions over `store`, with the workspace's files where it keeps
 * them: absent while that backend keeps none. */
export function directConversationActions(
	store: TeamClientStore,
	client: TeamClient,
	files: WorkspaceFiles | undefined,
): TeamChannelsActions {
	return channelsActions(store, client, files && { files, show: (file, bytes, target) => showReceivedFile(file.name, bytes, target) });
}
