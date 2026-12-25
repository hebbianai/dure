# The TCP ports this user's own processes listen on. Read by `sh -s` on the
# Host; prints facts between "@dure" markers and leaves every decision to
# `listening.rs`, which checks them again.
#
# Linux: the LISTEN rows of /proc/net/tcp and tcp6 whose uid is this user's,
# then which of this user's processes holds each socket. Elsewhere: lsof,
# limited to this user's processes, with each one's uid. A Host with neither
# prints no section.
echo "@dure ports 1"
uid=$(id -u) || exit 1
echo "@dure uid $uid"
if [ -r /proc/net/tcp ] && command -v awk >/dev/null 2>&1; then
	inodes=
	for table in /proc/net/tcp /proc/net/tcp6; do
		[ -r "$table" ] || continue
		echo "@dure ${table##*/}"
		rows=$(awk -v uid="$uid" '$4 == "0A" && $8 == uid' "$table")
		[ -n "$rows" ] || continue
		echo "$rows"
		inodes="$inodes $(echo "$rows" | awk '{ print $10 }')"
	done
	echo "@dure owners"
	if [ -n "${inodes# }" ]; then
		# A listing of every open file of this user's processes only says
		# which links to read: the name of a file can put any text into it.
		# Each link it names is then read by itself, and that alone says
		# which socket the process holds.
		printf '%s\n' /proc/[0-9]*/fd/[0-9]* | xargs ls -ld 2>/dev/null | awk -v inodes="$inodes" '
			BEGIN {
				n = split(inodes, list)
				for (i = 1; i <= n; i++) wanted["socket:[" list[i] "]"] = 1
			}
			NF >= 3 && ($NF in wanted) && $(NF - 1) == "->" && $(NF - 2) ~ "^/proc/[0-9]+/fd/[0-9]+$" { print $(NF - 2), $NF }
		' | while read -r link socket; do
			[ "$(readlink "$link" 2>/dev/null)" = "$socket" ] || continue
			pid=${link#/proc/}
			pid=${pid%%/*}
			inode=${socket#socket:\[}
			inode=${inode%\]}
			name=
			read -r name 2>/dev/null <"/proc/$pid/comm"
			# printf, not echo: a process names itself, and some shells'
			# echo reads backslashes in it.
			printf "%s %s %s\n" "$inode" "$pid" "$name"
		done
	fi
elif command -v lsof >/dev/null 2>&1; then
	echo "@dure lsof"
	lsof -nP -a -u "$uid" -iTCP -sTCP:LISTEN -F pcutn 2>/dev/null
fi
echo "@dure end"
