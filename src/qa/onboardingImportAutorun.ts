import { asParsedQaFlag, type ParsedQaFlag } from "@/lib/qa/qaFlag";

type QaLogger = (...args: unknown[]) => void;

export async function runOnboardingImportAutorun(
	flag: ParsedQaFlag | string,
	log: QaLogger,
): Promise<boolean> {
	const parsed = asParsedQaFlag(flag);
	if (parsed.tokens.has("onboardingimport")) {
		const { runOnboardingImportProbe, seedOnboardingSshHostFromQaFlag } =
			await import("@/qa/onboardingImportProbe");
		if (await seedOnboardingSshHostFromQaFlag(parsed.raw)) {
			window.location.reload();
			return true;
		}
		await runOnboardingImportProbe(log, parsed.raw);
	}
	if (parsed.tokens.has("onboardingcleanup")) {
		const { runOnboardingImportCleanup } = await import(
			"@/qa/onboardingImportProbe"
		);
		await runOnboardingImportCleanup(log);
	}
	return false;
}
