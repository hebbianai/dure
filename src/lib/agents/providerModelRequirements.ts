import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { t } from "@/lib/i18n";
import type { Provider } from "@/types";

/** What runs a launch's model: the backend's Chat runtime, or the installed
 * CLI a Terminal starts. Only the Chat runtime can pin a provider program
 * apart from the installed CLI that reports the model catalog. */
export type LaunchRuntime = "chat" | "terminal";

/** A runtime that is too old for a model: the version it needs and the one
 * that would run it. */
interface ModelRuntimeShortfall {
	readonly needed: string;
	readonly running: string;
}

const EXACT_VERSION = /^\d+\.\d+\.\d+$/u;

/** An exact `x.y.z` version, the only form a runtime version or a recorded
 * minimum takes; anything else is unknown. */
export function exactRuntimeVersion(value: unknown): string | undefined {
	return typeof value === "string" && EXACT_VERSION.test(value)
		? value
		: undefined;
}

/** Negative, zero or positive as `left` is older than, the same as or newer
 * than `right`. Both are exact versions. */
function compareRuntimeVersions(left: string, right: string): number {
	const leftParts = left.split(".").map(Number);
	const rightParts = right.split(".").map(Number);
	for (const [index, part] of leftParts.entries()) {
		const difference = part - (rightParts[index] ?? 0);
		if (difference !== 0) return difference;
	}
	return 0;
}

/** The provider-program version a launch on `runtime` runs, when the backend
 * pins it apart from the CLI that reported the catalog. A Terminal runs that
 * CLI itself, so its catalog never names a model it can't run. */
export function launchRuntimeVersion(
	catalog: { readonly chatRuntimeVersion?: string } | undefined,
	runtime: LaunchRuntime,
): string | undefined {
	return runtime === "chat" ? catalog?.chatRuntimeVersion : undefined;
}

/** Why a runtime at `runtimeVersion` can't run a model with this recorded
 * minimum. Undefined when it can, or when either version is unknown. */
export function modelRuntimeShortfall(
	model: { readonly minimumRuntimeVersion?: string },
	runtimeVersion: string | undefined,
): ModelRuntimeShortfall | undefined {
	const needed = model.minimumRuntimeVersion;
	return needed !== undefined &&
		runtimeVersion !== undefined &&
		compareRuntimeVersions(runtimeVersion, needed) < 0
		? { needed, running: runtimeVersion }
		: undefined;
}

/** The menu note for a model the Chat runtime can't run. */
export function modelRuntimeShortfallText(
	provider: Provider,
	{ needed, running }: ModelRuntimeShortfall,
): string {
	return t("agents.catalog.modelNeedsNewerRuntime", {
		program: PROVIDERS[provider].label,
		needed,
		running,
	});
}
