# Prepare the Linux OpenSSH client used by the Rust and CLI loopback labs.
set -eu
cc -shared -fPIC "$(dirname "$0")/login_home.c" -o "$1/login_home.so"
cat > "$1/login-ssh" <<'EOF'
#!/bin/sh
set -eu
export HOME="$(dirname "$0")"
unset SSH_AUTH_SOCK
if [ -f "$HOME/agent_key" ]; then
  # The private agent exits with the command it starts.
  exec ssh-agent sh -c 'ssh-add -q "$HOME/agent_key" && LD_PRELOAD="$HOME/login_home.so" exec ssh "$@"' sh "$@"
fi
LD_PRELOAD="$HOME/login_home.so" exec ssh "$@"
EOF
chmod 700 "$1/login-ssh"
