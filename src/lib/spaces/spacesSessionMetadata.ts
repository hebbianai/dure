import { shallow } from "zustand/shallow";
import { isExitedHmuxSession } from "@/lib/agents/agentRuntimeLiveness";
import type { HmuxSessionSummary } from "@/lib/ipc/hmuxContracts";

type Metadata = Readonly<Record<string, HmuxSessionSummary>>;
type Labels = Record<string, string | undefined>;
type Flags = Record<string, true>;

/** One current projection per subscriber. The runtime store replaces metadata
 * on every change; unrelated publications can reuse the exact same projection.
 * Output-only changes still compare the fields Spaces actually reads: the
 * name and build it displays, and which sessions the Host lists as ended.
 */
export function createSpacesSessionMetadataSelector() {
	let source: Metadata | undefined;
	let projection = {
		hostBuildByMetadataKey: {} as Labels,
		sessionNameByMetadataKey: {} as Labels,
		endedByMetadataKey: {} as Flags,
	};
	return ({ hmuxSessionMetadata }: { hmuxSessionMetadata: Metadata }) => {
		if (source === hmuxSessionMetadata) return projection;
		const hostBuildByMetadataKey: Labels = {};
		const sessionNameByMetadataKey: Labels = {};
		const endedByMetadataKey: Flags = {};
		for (const [key, metadata] of Object.entries(hmuxSessionMetadata)) {
			hostBuildByMetadataKey[key] = metadata.hostBuildVersion;
			sessionNameByMetadataKey[key] = metadata.sessionName;
			if (isExitedHmuxSession(metadata)) endedByMetadataKey[key] = true;
		}
		if (
			!shallow(projection.hostBuildByMetadataKey, hostBuildByMetadataKey) ||
			!shallow(projection.sessionNameByMetadataKey, sessionNameByMetadataKey) ||
			!shallow(projection.endedByMetadataKey, endedByMetadataKey)
		) {
			projection = {
				hostBuildByMetadataKey,
				sessionNameByMetadataKey,
				endedByMetadataKey,
			};
		}
		source = hmuxSessionMetadata;
		return projection;
	};
}
