/** Codex Cloud error rows and the reasons that follow them, for both chat fixtures. */
export const cloudTurnFailures = [
	{
		code: "cloud_cli_missing",
		reason: "provider_error",
		words: "Install Codex CLI 0.179.0 or later to run on Codex Cloud.",
	},
	{
		code: "cloud_cli_old",
		reason: "provider_error",
		words: "Update Codex CLI to 0.179.0 or later to run on Codex Cloud.",
	},
	{
		code: "cloud_sign_in",
		reason: "authentication_failed",
		words: "Sign in to Codex with a ChatGPT account that has access to Codex Cloud.",
	},
	{
		code: "cloud_environment_unavailable",
		reason: "provider_error",
		words: "Check the environment ID and publish the environment in Codex.",
	},
	{
		code: "cloud_turn_failed",
		reason: "provider_error",
		words: "Codex Cloud could not finish the turn. Check the thread in Codex before retrying.",
	},
	{
		code: "cloud_not_resumable",
		reason: "provider_error",
		words: "This agent cannot resume without its cloud thread ID. Check the thread in Codex.",
	},
] as const;
