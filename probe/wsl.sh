set -u
case "$1" in
root)
  useradd -m -s /bin/bash -u 1000 person 2>/dev/null; printf '[boot]\nsystemd=true\n[user]\ndefault=person\n' > /etc/wsl.conf
  curl -fsSL https://github.com/hebbianai/dure/releases/download/v0.3.78/Dure_backend_0.3.78_linux_x86_64.tar.gz | tar -xz -C /home/person --one-top-level=backend
  chown -R person:person /home/person/backend; command -v git node ;;
speed)
  for base in /mnt/c/speed ~/speed; do mkdir -p $base; ( cd $base && git init -q . && echo "== $base" && time (for i in $(seq 1 1000); do echo $i > f$i; done; git add . 2>/dev/null; git status --short | wc -l) ); done ;;
person)
  cd ~; D=~/backend/dure-cli/current/commands/dure; ls -la $D ~/backend/dure-cli/current
  loginctl show-user person 2>/dev/null | grep -i linger
  time timeout 60 "$D" backend activate --json 2>&1 | cut -c1-600
  timeout 20 "$D" ls 2>&1 | head -5; pgrep -af control-plane | cut -c1-160 ;;
state) uptime -s; pgrep -af 'control-plane serve' | cut -c1-90 || echo "no backend running" ;;
esac
