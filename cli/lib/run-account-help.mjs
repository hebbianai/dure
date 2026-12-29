/** Which account a new Run uses, for dure run --help. */
export const RUN_ACCOUNT_HELP = `  --account ID|default  Pin this start to an ID from dure accounts list
    or the provider's default login. Otherwise Dure uses the app selection.
    While the app is closed it uses the account the app last selected,
    or the provider's default login.
    Recovery can change accounts at a limit.
    Dure prefers an account the lead isn’t using if it has room.
  --no-recovery  Stay on that account even at a limit.`;
