set -eu
cd crates/dure-app
sed -i '/^#\[cfg(not(unix))\]$/{N;d}' control-plane/src/lib.rs
sed -i '/^#!\[cfg(unix)\]$/d' backend-client/src/lib.rs provider-profile/src/lib.rs
sed -i '/^#\[cfg(not(unix))\]/{N;d}' ../hebbian-process-sampler/src/lib.rs
git diff --stat
