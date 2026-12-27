import { createClaudeAgentSdkQueryFactory } from "./agent-sdk-query.mjs";
import { createClaudeAgentSdkHistoryReader } from "./agent-sdk-history.mjs";
import {
	claudeRuntimeArtifactDescriptor,
	isClaudeRuntimeArtifactUntouched,
} from "./claude-runtime-artifact.mjs";
import { ensureClaudeRuntimeArtifact } from "./claude-runtime-provision.mjs";
import { loadPinnedClaudeSdkRuntime } from "./sdk-runtime.mjs";
import { startSharedClaudeSdkHostServer } from "./shared-sdk-host-server.mjs";

export async function startProductionSharedClaudeSdkHost(options) {
	const runtime = await loadPinnedClaudeSdkRuntime();
	const { claudeCodeVersion, sdkVersion } = runtime.metadata;
	let descriptor = null;
	let prepared;
	const prepareProgram = async () => {
		const runtimeArtifact = await ensureClaudeRuntimeArtifact({
			claudeCodeVersion,
			runtimeRoot: options?.runtimeRoot,
			runtimeSource: runtime.runtimeSource,
			sdkVersion,
		});
		descriptor = claudeRuntimeArtifactDescriptor(runtimeArtifact);
		return {
			createQuery: createClaudeAgentSdkQueryFactory({
				claudeCodeVersion,
				createRelaySpawner: options.createRelaySpawner,
				runtimeArtifact,
				sdkVersion,
				startup: runtime.startup,
				usageLimitErrorPrefixes: runtime.usageLimitErrorPrefixes,
			}),
			runtimeArtifact,
		};
	};
	/** The installed program, ready for a chat. Its file is looked at before each: a
	 * touched one is hashed against its manifest again, and one whose folder is gone is
	 * downloaded. Chats that start meanwhile wait for the same. */
	const program = async () => {
		const known = prepared && (await prepared);
		if (known && isClaudeRuntimeArtifactUntouched(known.runtimeArtifact)) return known;
		prepared = prepareProgram().catch((error) => {
			prepared = undefined;
			throw error;
		});
		return prepared;
	};
	const server = await startSharedClaudeSdkHostServer({
		...options,
		async createQuery(context) {
			const { createQuery } = await program();
			return createQuery(context);
		},
		readHistory: createClaudeAgentSdkHistoryReader({
			getSessionMessages: runtime.getSessionMessages,
		}),
	});
	return Object.freeze({
		get runtime() {
			return descriptor;
		},
		sdk: runtime.metadata,
		server,
	});
}
