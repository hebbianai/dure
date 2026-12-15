#!/bin/sh
# #1631: inside one app's own session bus, a log of every Notify call the app
# makes and the id each was answered (#1937: every method return), of every
# CloseNotification call and NotificationClosed signal, and a notification
# daemon that draws them on the run's display, then the command
# (tauri-driver). The daemon starts again whenever the alerts phase stops it
# by the pid it wrote, which clears what it drew.
#   team-two-app-notify-session.sh <directory> <dunstrc> <command...>
set -u
dir=$1
config=$2
shift 2
dbus-monitor --session \
  "type='method_call',interface='org.freedesktop.Notifications',member='Notify'" \
  "type='method_return'" \
  "type='method_call',interface='org.freedesktop.Notifications',member='CloseNotification'" \
  "type='signal',interface='org.freedesktop.Notifications',member='NotificationClosed'" \
  > "$dir/notify.log" 2>&1 &
(
  while [ ! -e "$dir/stop" ]; do
    dunst -config "$config" >> "$dir/dunst.log" 2>&1 &
    echo $! > "$dir/dunst.pid"
    wait $!
    sleep 1
  done
) &
exec "$@"
