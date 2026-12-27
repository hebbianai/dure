import { sha256Hex } from "@/lib/platform/sha256";

export interface PromptIdentity {
	promptDigest: string;
	promptLen: number;
}

export async function computeTextDigest(value: string): Promise<string> {
	return `sha256:${await sha256Hex(new TextEncoder().encode(value))}`;
}

export async function computePromptIdentity(
	prompt: string,
): Promise<PromptIdentity> {
	const encoded = new TextEncoder().encode(prompt);
	return {
		promptDigest: await computeTextDigest(prompt),
		promptLen: encoded.byteLength,
	};
}
