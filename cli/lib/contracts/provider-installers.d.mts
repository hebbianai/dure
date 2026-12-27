export const POSIX_PROVIDER_INSTALLERS: {
	readonly [provider: string]:
		| { readonly url: string; readonly shell: "sh" | "bash"; readonly folder: string }
		| undefined;
};
