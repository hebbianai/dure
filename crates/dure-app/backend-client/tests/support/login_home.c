// Linux OpenSSH expands ~/.ssh with getpwuid, ignoring HOME. Only the lab's
// ssh child loads this shim. Give it the disposable HOME as its account home,
// without changing the system account or touching the real ~/.ssh.
#include <pwd.h>
#include <stdlib.h>

struct passwd *getpwuid(uid_t uid) {
    static struct passwd entry;
    static char buffer[16384];
    struct passwd *result = NULL;
    if (getpwuid_r(uid, &entry, buffer, sizeof buffer, &result) || !result)
        return NULL;
    entry.pw_dir = getenv("HOME");
    return &entry;
}
