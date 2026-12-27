/** Which account a new Run uses, for dure run --help. */
export const RUN_ACCOUNT_HELP = `Without --account a Run, headless or not, uses the provider account selected in the app. While the app
is closed it uses the account the app last selected, or the provider's default login when the app
selected none or never ran here. A last-selected account that is signed out or no longer on the
backend is refused by name before anything starts. When the selected account is at its limit, a new
Run can use another signed-in account with room allowed by recovery. If a lead started the Run,
Dure prefers an account the lead isn’t using, while that has real room. It then takes the one whose
usage would be lost first and spreads agents that start together. A named or saved cloud environment
keeps its login. Other cloud starts move only if the destination is verified. A provider default stays
when its organization or plan is unknown. The Run tells you which account it uses. --account and
--no-recovery keep the chosen account even at its limit. --account selects an exact account ID; --account default uses the provider's default login. It accepts app account
IDs and the IDs registered on the backend, the same IDs runs switch-account accepts, also while the app
is closed; dure recovery get PROVIDER lists registered IDs. --no-recovery keeps the Agent on that
account: automatic account recovery never moves it (dure runs recovery NAME on|off changes that later).`;
