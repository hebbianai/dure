/** What a move's refusal for a background session names for `claude stop`:
 * its ID and the account's own folder, each when it can stand in a command
 * line, and the name of the agent's folder, which tells its sessions apart
 * (#3893). */
export const moveBackgroundDetails = (details) => {
  const { backgroundSessionId: id, accountFolder: folder, agentFolder: name } = details ?? {};
  return {
    ...(typeof id === "string" && /^[A-Za-z0-9][A-Za-z0-9-]{0,63}$/.test(id) ? { backgroundSessionId: id } : {}),
    ...(typeof folder === "string" && /^\/[^\p{Cc}\u202a-\u202e\u2066-\u2069]{0,1023}$/u.test(folder)
      ? { accountFolder: folder } : {}),
    ...(typeof name === "string" && /^[^/\p{Cc}\u202a-\u202e\u2066-\u2069]{1,255}$/u.test(name) ? { agentFolder: name } : {}),
  };
};
