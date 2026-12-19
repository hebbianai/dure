/** The backend's refusal of a switch that would make an account share its
 * conversations when nobody agreed to it (#2046). */
export const SHARING_NOT_AGREED = "account_switch_shares_conversations";

const SHARING_REFUSED = /^account_conversations?_[a-z_]+$/;

/** Whether the backend refused a switch over sharing conversations. */
export const isSharingRefusal = (code) => code === SHARING_NOT_AGREED || SHARING_REFUSED.test(code);

/** The backend's sentence for such a refusal: it names the conversation in the
 * way, or how much room is missing, which the code can't. Undefined for any
 * other refusal, and for a sentence with a path, which stays on that host. */
export const sharingRefusalSentence = ({ code, message }) =>
  isSharingRefusal(code) && !/[/\\~]/.test(message) ? message : undefined;
