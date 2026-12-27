import { invoke, type InvokeArgs } from "@tauri-apps/api/core";
import { notePageRead, pageWork } from "@/lib/workspace/performance/pageWork";

type Operation<Key> = Key extends `read.${infer Name}` ? Name : never;
type ReadName = Operation<keyof typeof pageWork.counts>;

const replies: Partial<
	Record<ReadName, "event.accountRead" | "event.usageRead">
> = {
	account_login_identity: "event.accountRead",
	account_usage_check_behind: "event.accountRead",
	usage_recent_snapshot: "event.usageRead",
	usage_stats: "event.usageRead",
};

/** Count requests at the transport, after caching and coalescing. */
export function invokePageRead<T>(
	operation: ReadName,
	args?: InvokeArgs,
): Promise<T> {
	notePageRead(operation);
	const result =
		args === undefined ? invoke<T>(operation) : invoke<T>(operation, args);
	const event = replies[operation];
	if (!event) return result;
	return result.then((value) => {
		pageWork.counts[event]++;
		return value;
	});
}
