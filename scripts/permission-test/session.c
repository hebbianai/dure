// The program for the permission test of #4060, never released. It carries
// Dure's name and ID, so macOS may let it use what a person allowed Dure.
//
// It therefore takes no input: arguments and the environment are ignored, it
// reads no file, and it starts only /bin/ls, with an empty environment. It opens no folder's files, takes no picture and sends no
// data: it notes whether macOS would let it, and ends within an hour.
#include <ApplicationServices/ApplicationServices.h>
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <pwd.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define LIFETIME_SECONDS 3600
#define ROUND_SECONDS 15
#define QUICK_ROUNDS 8 /* then once a minute */

static int results = -1;

static void note(const char *format, ...) {
	char line[512];
	time_t now = time(NULL);
	size_t used = strftime(line, sizeof line, "%H:%M:%S ", localtime(&now));
	used += (size_t)snprintf(line + used, sizeof line - used, "%s %d: ", NAME, getpid());
	va_list values;
	va_start(values, format);
	int added = vsnprintf(line + used, sizeof line - used - 1, format, values);
	va_end(values);
	used = strlen(line);
	if (added < 0) return;
	line[used] = '\n';
	(void)write(results, line, used + 1);
}

static void asked_to_end(int number) {
	(void)number;
	static const char text[] = "         " NAME ": macOS asked a session program to end\n";
	(void)write(results, text, sizeof text - 1);
	_exit(0);
}

#ifndef HEARTBEAT_ONLY
/** Whether `ls`, started by this program as an agent's tool would be, may open
 * `path`. What it lists goes nowhere. */
static int tool_may_open(char *path) {
	posix_spawn_file_actions_t files;
	posix_spawn_file_actions_init(&files);
	posix_spawn_file_actions_addopen(&files, 0, "/dev/null", O_RDONLY, 0);
	posix_spawn_file_actions_addopen(&files, 1, "/dev/null", O_WRONLY, 0);
	posix_spawn_file_actions_addopen(&files, 2, "/dev/null", O_WRONLY, 0);
	char *const arguments[] = {"/bin/ls", path, NULL};
	char *const nothing[] = {NULL};
	pid_t child;
	int status = -1;
	int failed = posix_spawn(&child, arguments[0], &files, NULL, arguments, nothing);
	posix_spawn_file_actions_destroy(&files);
	if (failed || waitpid(child, &status, 0) < 0) return 0;
	return WIFEXITED(status) && WEXITSTATUS(status) == 0;
}

/** An address on this Mac's own network that is not the router. Only whether
 * macOS lets the connection start matters, so nobody has to be there. */
static int neighbour(struct sockaddr_in *address) {
	struct ifaddrs *all, *one;
	int found = 0;
	if (getifaddrs(&all)) return 0;
	for (one = all; one && !found; one = one->ifa_next) {
		if (!one->ifa_addr || one->ifa_addr->sa_family != AF_INET || strncmp(one->ifa_name, "en", 2) || !(one->ifa_flags & IFF_BROADCAST)) continue;
		*address = *(struct sockaddr_in *)one->ifa_addr;
		uint32_t own = ntohl(address->sin_addr.s_addr);
		uint32_t other = (own & 0xffffff00) | ((own & 0xff) == 213 ? 214 : 213);
		address->sin_addr.s_addr = htonl(other);
		address->sin_port = htons(80);
		found = 1;
	}
	freeifaddrs(all);
	return found;
}

static void check_network(void) {
	struct sockaddr_in address;
	if (!neighbour(&address)) {
		note("local network: this Mac has no network");
		return;
	}
	int connection = socket(AF_INET, SOCK_STREAM, 0);
	int wait_seconds = 3;
	setsockopt(connection, IPPROTO_TCP, 0x20 /* TCP_CONNECTIONTIMEOUT */, &wait_seconds, sizeof wait_seconds);
	int error = connect(connection, (struct sockaddr *)&address, sizeof address) ? errno : 0;
	close(connection);
	note("local network: %s", error == EHOSTUNREACH ? "BLOCKED" : "allowed");
}

static void check_folder(const char *home, const char *name) {
	char path[1024];
	snprintf(path, sizeof path, "%s/%s", home, name);
	DIR *folder = opendir(path);
	int readable = folder && (errno = 0, readdir(folder) != NULL);
	if (folder) closedir(folder);
	note("%s: %s; a tool it starts: %s", name, readable ? "allowed" : "BLOCKED", tool_may_open(path) ? "allowed" : "BLOCKED");
}

static void check_permissions(const char *home) {
	check_folder(home, "Desktop");
	check_folder(home, "Documents");
	check_folder(home, "Downloads");
	// Only Full Disk Access opens this folder.
	check_folder(home, "Library/Safari");
	note("screen recording: %s", CGPreflightScreenCaptureAccess() ? "allowed" : "BLOCKED");
	AEAddressDesc finder;
	static const char identifier[] = "com.apple.finder";
	AECreateDesc(typeApplicationBundleID, identifier, sizeof identifier - 1, &finder);
	OSStatus answer = AEDeterminePermissionToAutomateTarget(&finder, typeWildCard, typeWildCard, false);
	AEDisposeDesc(&finder);
	note("control of Finder: %s (%d)", answer == noErr ? "allowed" : answer == -1744 ? "macOS would ask" : "BLOCKED", (int)answer);
}
#endif

int main(void) {
	const struct passwd *person = getpwuid(getuid());
	if (!person) return 1;
	char path[1024];
	snprintf(path, sizeof path, "%s/Library/Application Support/Dure permission test/results.txt", person->pw_dir);
	results = open(path, O_WRONLY | O_APPEND | O_NOFOLLOW | O_CLOEXEC);
	if (results < 0) return 1;
	signal(SIGTERM, asked_to_end);
	alarm(LIFETIME_SECONDS);
	time_t end = time(NULL) + LIFETIME_SECONDS - 60;
	note("started");
#ifndef HEARTBEAT_ONLY
	// One of the session programs asks; the others only stay, as more agents would.
	int asks = flock(results, LOCK_EX | LOCK_NB) == 0;
	if (asks) {
		check_network();
		check_permissions(person->pw_dir);
	}
#endif
	for (int round = 0; time(NULL) < end; round++) {
		sleep(round < QUICK_ROUNDS ? ROUND_SECONDS : 60);
#ifndef HEARTBEAT_ONLY
		if (asks) {
			check_network();
			continue;
		}
#endif
		note("still running");
	}
	note("ended by itself after an hour");
	return 0;
}
