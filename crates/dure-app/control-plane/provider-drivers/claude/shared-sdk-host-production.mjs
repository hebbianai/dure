import { createClaudeAgentSdkQueryFactory } from "./agent-sdk-query.mjs";
import { createClaudeAgentSdkHistoryReader } from "./agent-sdk-history.mjs";
import {
	claudeRuntimeArtifactDescriptor,
	isClaudeRuntimeArtifactUntouched,
} from "./claude-runtime-artifact.mjs";
import { ensureClaudeRuntimeArtifact } from "./claude-runtime-provision.mjs";
import { loadPinnedClaudeSdkRuntime } from "./sdk-runtime.mjs";
import { startSharedClaudeSdkHostServer } from "./shared-sdk-host-server.mjs";

/** What `prepare` made from the installed program, for every chat of a host. Its file
 * is looked at before each chat: a touched one is hashed against its manifest again,
 * and a missing one is downloaded, once for all the chats that wait for it. */
function keptProgram(prepare) {
	let kept;
	const renew = () => {
		const renewed = prepare();
		kept = renewed;
		renewed.catch(() => {
			if (kept === renewed) kept = undefined;
		});
		return renewed;
	};
	return async () => {
		const seen = kept;
		if (seen !== undefined) {
			const program = await seen;
			if (isClaudeRuntimeArtifactUntouched(program.runtimeArtifact)) return program;
		}
		// Another chat may have begun to renew it meanwhile.
		return kept === undefined || kept === seen ? renew() : kept;
	};
}

export async function startProductionSharedClaudeSdkHost(options) {
	const runtime = await loadPinnedClaudeSdkRuntime();
	const { claudeCodeVersion, sdkVersion } = runtime.metadata;
	let descriptor = null;
	const program = keptProgram(async () => {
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
				runtimeArtifact,
				sdkVersion,
				startup: runtime.startup,
				usageLimitErrorPrefixes: runtime.usageLimitErrorPrefixes,
			}),
			runtimeArtifact,
		};
	});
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
