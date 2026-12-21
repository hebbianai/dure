import { asParsedQaFlag, type ParsedQaFlag } from "@/lib/qa/qaFlag";

type QaLogger = (...args: unknown[]) => void;

/** Run the asynchronous fixture setup shared by native QA autoruns using exact
 * parsed flag tokens and key=value pairs. */
export async function prepareQaAutorun(
	flag: ParsedQaFlag | string,
	log: QaLogger,
): Promise<"ready" | "reloading"> {
	const parsed = asParsedQaFlag(flag);
	if (
		parsed.tokens.has("onboardingimport") ||
		parsed.tokens.has("onboardingcleanup")
	) {
		const { runOnboardingImportAutorun } = await import(
			"@/qa/onboardingImportAutorun"
		);
		if (await runOnboardingImportAutorun(parsed, log)) return "reloading";
	}

	if (parsed.pairs.has("localproject")) {
		const { runQaLocalProjectFlag } = await import("@/lib/qa/qaLocalProject");
		await runQaLocalProjectFlag(parsed.raw, log);
	}
	if (parsed.pairs.has("sshproject")) {
		const { runQaSshProjectFlag } = await import("@/lib/qa/qaSshProject");
		await runQaSshProjectFlag(parsed.raw, log);
	}
	if (parsed.pairs.has("hmuxconversion-project")) {
		const { runHmuxSessionConversionQaFlag } = await import(
			"@/lib/hmux/conversion/hmuxSessionConversionQa"
		);
		await runHmuxSessionConversionQaFlag(parsed.raw, log);
	}
	const removal = parsed.pairs.get("agentremoval");
	if (removal !== undefined) {
		const { runAgentRemovalQa } = await import("@/qa/agentRemoval");
		await runAgentRemovalQa(removal);
	}
	return "ready";
}
