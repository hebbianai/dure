// Adding a login `dure accounts add` can't sign in on a backend's host: a
// person runs the provider's own sign-in there, in the account's folder, then
// registers the folder with `dure accounts register`.
import { PROVIDERS } from "./contracts/provider-catalog.mjs";

export const REGISTER_OPERATION = "provider_credential_profile.register";

const catalogEntry = (providerId) => (Object.hasOwn(PROVIDERS, providerId) ? PROVIDERS[providerId] : undefined);

/** The provider's own sign-in, as run on a backend's host, which may have no
 * browser. */
export function hostSignInCommand(providerId) {
  const provider = catalogEntry(providerId);
  return provider?.remoteLoginCmd ?? provider?.loginCmd;
}

/** The commands that sign `providerId` in to the folder `directory`, run on
 * the backend's host. */
export function hostSignInLines(providerId, directory) {
  const path = `~/.dure/accounts/${directory}`;
  const provider = catalogEntry(providerId);
  const login = hostSignInCommand(providerId);
  return [`  mkdir -p ${path}`, `  chmod 700 ~/.dure/accounts ${path}`,
    ...(provider?.configEnv && login ? [`  ${provider.configEnv}=${path} ${login}`] : [])];
}

/** Every command that adds the login by hand, or undefined where that can't
 * work: the backend registers no logins, or the provider has no separate
 * accounts, or its own sign-in would sign the person's own login in. Without
 * a `directory`, the person names it: only the backend knows which are free. */
export function signInByHand({ providerId, directory }, profile) {
  const provider = catalogEntry(providerId);
  if (!provider?.configEnv || provider.accountsThroughDure ||
    !profile?.expected?.capabilities?.includes(REGISTER_OPERATION)) return undefined;
  const folder = directory ?? `${providerId}-NAME`;
  return [
    `To sign ${providerId} in by hand instead, run on that host${directory ? "" : ", with a name of your own for NAME"}:`,
    ...hostSignInLines(providerId, folder),
    "Then register it from this computer:",
    `  dure accounts register ${providerId} --dir ${folder} --backend ${profile.id}`,
  ].join("\n");
}
