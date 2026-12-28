#!/usr/bin/env bash
# Run only in a fresh network, process and mount namespace.
set -euo pipefail
app=$(realpath -e "${1:?pass the debug executable with the test registration}")
xvfb=$(realpath -e "${XVFB:-$(command -v Xvfb)}")
testdir=$(cd "$(dirname "$0")" && pwd)
[[ -x $app && -x $xvfb && $EUID -ne 0 ]]
mounts=()
for dir in /bin /lib /lib64; do
    if [[ -d $dir ]]; then mounts+=(--ro-bind "$dir" "$dir"); fi
done
if [[ -n ${TEST_FONTS:-} ]]; then
    mounts+=(--ro-bind "$TEST_FONTS" /fonts)
fi
for dir in /usr/share/applications /usr/lib/chatgpt; do
    if [[ -d $dir ]]; then mounts+=(--tmpfs "$dir"); fi
done
exec bwrap --die-with-parent --unshare-all --new-session --clearenv \
    --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv XVFB /fixture/Xvfb \
    --ro-bind /usr /usr --ro-bind /etc /etc "${mounts[@]}" \
    --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run \
    --ro-bind "$app" /fixture/app --ro-bind "$xvfb" /fixture/Xvfb \
    --ro-bind "$testdir" /fixture/tests/native_chat \
    --ro-bind "$testdir/../reconnect.py" /fixture/tests/reconnect.py \
    --chdir /fixture/tests/native_chat -- python3 -B check.py "${@:2}"
