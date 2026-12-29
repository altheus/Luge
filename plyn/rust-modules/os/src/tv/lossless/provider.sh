# Run by Homebrew Channel only on the owner's eligible TV. The calling Rust
# code supplies the operation, numeric app UID, pins and verified base64 bytes.
set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
umask 077
finish() { printf 'LUGE_%s' "$1"; exit 0; }
[ "$(id -u)" = 0 ] || finish ROOT
case "$operation" in enable|repair|confirm|remove) ;; *) finish APPROVAL ;; esac
if [ "$operation" != remove ]; then
    [ "$(uname -r)" = 4.4.84 ] && [ "$(uname -m)" = aarch64 ] || finish SYSTEM
    case "$app_uid" in ''|0|*[!0-9]*) finish ACCESS ;; esac
fi

base=/var/lib/webosbrew
dir=$base/luge-lossless
lock=/var/run/luge-lossless.lock
jail=/var/palm/jail/io.github.altheus.luge
node=$jail/dev/earc_route
owned=$jail/dev/.luge-lossless
anchor=$owned/grant
params=/sys/module/earc_route/parameters
ko=$dir/earc_route-4.4.ko
loader=$dir/earc-route-load.sh

# No writable or linked ancestor of a file the installer will change.
trusted() {
    [ -d "$1" ] && [ ! -L "$1" ] || return 1
    case "$(stat -c '%u:%a' "$1")" in 0:700|0:710|0:711|0:750|0:751|0:755) return 0 ;; esac
    return 1
}
absent() { [ ! -e "$1" ] && [ ! -L "$1" ]; }
private() { [ -f "$1" ] && [ ! -L "$1" ] && [ "$(stat -c '%u:%a:%h' "$1")" = 0:600:1 ]; }
trusted /var/lib && trusted "$base" || finish SYSTEM
if ! trusted /var/run; then
    [ "$(readlink -f /var/run)" = /run ] && trusted /run || finish SYSTEM
    lock=/run/luge-lossless.lock
fi
mkdir "$lock" 2>/dev/null || finish BUSY
trap 'rmdir "$lock" 2>/dev/null || :' EXIT
# The service queue can deliver requests out of order. Keep the latest
# operation in the root-owned run directory for this boot, even when Remove
# finds no files. The directory lock also serializes the marker update.
last=$lock.last
mark() {
    absent "$lock/next" || finish VERIFY
    printf '%s:%s:%s\n' "$sec" "$ns" "$1" > "$lock/next"
    private "$lock/next" || finish VERIFY
    mv -f "$lock/next" "$last" || finish ACCESS
}
newer=1
if ! absent "$last"; then
    private "$last" || finish VERIFY
    IFS=: read -r prev frac phase extra <"$last" || finish VERIFY
    case "$prev" in ''|*[!0-9]*) finish VERIFY ;; esac
    case "$frac" in ''|*[!0-9]*) finish VERIFY ;; esac
    [ -z "$extra" ] || finish VERIFY
    if [ "$sec" -lt "$prev" ] || { [ "$sec" -eq "$prev" ] && [ "$ns" -lt "$frac" ]; }; then
        finish APPROVAL
    fi
    if [ "$sec" = "$prev" ] && [ "$ns" = "$frac" ]; then newer=0; fi
fi
if [ "$operation" = confirm ]; then
    [ "$newer" = 0 ] && [ "$phase" = enable.ready ] || finish APPROVAL
elif [ -n "$module_data" ]; then
    [ "$newer" = 0 ] && [ "$phase" = "$operation.fetch" ] || finish APPROVAL
else
    [ "$newer" = 1 ] || finish APPROVAL
fi
mark "$operation.start"
if absent "$dir"; then
    case "$operation" in
        remove) absent "$owned" || finish ACCESS; finish REMOVED ;;
        repair|confirm) finish APPROVAL ;;
        enable) mkdir "$dir" || finish SYSTEM ;;
    esac
fi
trusted "$dir" && [ "$(stat -c %a "$dir")" = 700 ] || finish SYSTEM
absent "$dir/consent" || private "$dir/consent" || finish VERIFY
# Only a node identified by this installer's receipt can be retired.
jail_ok() {
    trusted /var/palm && trusted /var/palm/jail && trusted "$jail" && trusted "$jail/dev"
}
fingerprint() { stat -c '%d:%i:%t:%T:%u' "$1"; }
anchor_ok() {
    trusted "$owned" && [ "$(stat -c %a "$owned")" = 700 ] &&
        [ -c "$anchor" ] && [ ! -L "$anchor" ]
}
ours() {
    [ -c "$node" ] && [ ! -L "$node" ] && anchor_ok &&
        [ "$(fingerprint "$anchor")" = "$(fingerprint "$node")" ]
}
if [ "$operation" = remove ]; then
    rm -f "$dir/consent"
    absent "$dir/consent" || finish ACCESS
    if ! absent "$dir/grant"; then
        private "$dir/grant" && [ "$(cat "$dir/grant")" = luge-grant-v1 ] || finish ACCESS
        jail_ok || finish ACCESS
        if ! absent "$node"; then
            ours || finish ACCESS
            rm -f "$node"
        fi
        absent "$node" || finish ACCESS
        if ! absent "$owned"; then
            trusted "$owned" && [ "$(stat -c %a "$owned")" = 700 ] || finish ACCESS
            if ! absent "$anchor"; then anchor_ok || finish ACCESS; rm -f "$anchor"; fi
            rmdir "$owned" || finish ACCESS
        fi
        rm -f "$dir/grant"
    fi
    absent "$owned" || finish ACCESS
    for file in "$ko" "$ko.new" "$loader" "$loader.new"; do
        absent "$file" || private "$file" || finish ACCESS
        rm -f "$file"
    done
    # Loaded modules can be shared. Leave them alone until the next TV reboot.
    rmdir "$dir" || finish ACCESS
    finish REMOVED
fi
jail_ok || finish ACCESS
for file in "$dir/grant" "$ko" "$loader" "$ko.new" "$loader.new"; do
    absent "$file" || private "$file" || finish VERIFY
done
if [ "$operation" = enable ]; then
    # A new approval supersedes an earlier installation's pending work.
    rm -f "$dir/consent"
fi
if [ "$operation" = repair ]; then
    private "$dir/consent" && [ "$(cat "$dir/consent")" = 'luge-hbr-v1' ] || finish APPROVAL
fi
absent "$dir/grant" || [ "$(cat "$dir/grant")" = luge-grant-v1 ] || finish ACCESS
if absent "$dir/grant"; then absent "$owned" || finish ACCESS; fi
foreign=0
if ! absent "$node" && ! ours; then
    # A provider may already have exposed its device. Check it in place
    # without claiming ownership. Never replace a mismatched receipt.
    absent "$dir/grant" && absent "$owned" && [ -c "$node" ] && [ ! -L "$node" ] || finish PROVIDER
    foreign=1
fi

valid() {
    private "$1" && [ "$(sha256sum "$1" | cut -d ' ' -f 1)" = "$2" ]
}
load_pinned() {
    if ! valid "$ko" "$module_hash" || ! valid "$loader" "$loader_hash"; then
        if [ -z "$module_data" ] || [ -z "$loader_data" ]; then
            mark "$operation.fetch"
            finish FETCH
        fi
        printf '%s' "$module_data" | base64 -d > "$ko.new" || finish VERIFY
        printf '%s' "$loader_data" | base64 -d > "$loader.new" || finish VERIFY
        valid "$ko.new" "$module_hash" && valid "$loader.new" "$loader_hash" || finish VERIFY
        mv -f "$ko.new" "$ko"
        mv -f "$loader.new" "$loader"
    fi
    # The upstream loader examines every matching kernel object beside it.
    set -- "$dir"/earc_route-*.ko
    [ "$#" = 1 ] && [ "$1" = "$ko" ] || finish VERIFY
    valid "$ko" "$module_hash" && valid "$loader" "$loader_hash" || finish VERIFY
    cd /
    env -i PATH="$PATH" /bin/sh "$loader" --check </dev/null >/dev/null 2>&1 || finish SYSTEM
    absent /sys/module/earc_route && absent /dev/earc_route || finish PROVIDER
    # This pinned 4.4 loader emits this success line only on a successful
    # insertion by this invocation and enabled=1. A racing provider fails
    # insertion and must never be treated as ours.
    result=$(env -i PATH="$PATH" /bin/sh "$loader" --dts-hd </dev/null 2>/dev/null) || finish SYSTEM
    case "$result" in
        *"earc-route: PASSTHROUGH ACTIVE (until reboot); EXPERIMENTAL ("*) ;;
        *) finish PROVIDER ;;
    esac
    # Only the module loaded by this invocation is initialised. Never retune
    # another app's provider or change an LG audio preference.
    [ -d "$params" ] && [ -w "$params/es_ch" ] && [ -w "$params/es_rate" ] &&
        [ -w "$params/es_out" ] && [ -w "$params/enabled" ] || finish PROVIDER
    printf '8\n' > "$params/es_ch"
    printf '192000\n' > "$params/es_rate"
    printf '1\n' > "$params/es_out"
    if [ -e "$params/arc_type" ]; then printf '6\n' > "$params/arc_type"; fi
    printf '1\n' > "$params/enabled"
}
if absent /sys/module/earc_route; then
    [ "$operation" != confirm ] && [ "$foreign" = 0 ] || finish PROVIDER
    absent /dev/earc_route || finish PROVIDER
    load_pinned
fi
[ "$(cat "$params/es_ch")" = 8 ] && [ "$(cat "$params/es_rate")" = 192000 ] &&
    [ "$(cat "$params/es_out")" = 1 ] && [ "$(cat "$params/enabled")" = 1 ] || finish PROVIDER
[ ! -e "$params/arc_type" ] || [ "$(cat "$params/arc_type")" = 6 ] || finish PROVIDER
[ -c /dev/earc_route ] && [ ! -L /dev/earc_route ] || finish PROVIDER
dev=$(cat /sys/class/misc/earc_route/dev)
minor=$(printf '%s' "$dev" | cut -d: -f2)
case "$minor" in ''|*[!0-9]*) finish PROVIDER ;; esac
[ "$dev" = "10:$minor" ] && [ "$minor" -lt 256 ] || finish PROVIDER
device=$(printf 'a:%x' "$minor")
[ "$(stat -c '%t:%T' /dev/earc_route)" = "$device" ] || finish PROVIDER
jail_ok || finish ACCESS
if [ "$foreign" = 1 ]; then
    [ "$(stat -c '%t:%T' "$node")" = "$device" ] || finish PROVIDER
fi
if [ "$operation" = confirm ]; then
    if [ "$foreign" = 0 ]; then
        private "$dir/grant" && ours && [ "$(stat -c '%u:%a' "$node")" = "$app_uid:600" ] &&
            [ "$(stat -c '%t:%T' "$node")" = "$device" ] || finish ACCESS
    fi
    printf 'luge-hbr-v1' > "$dir/consent"
    private "$dir/consent" && [ "$(cat "$dir/consent")" = luge-hbr-v1 ] || finish ACCESS
    finish APPROVED
fi
if [ "$foreign" = 1 ]; then
    mark "$operation.ready"
    finish READY
fi
if ours && [ "$(stat -c '%t:%T:%u' "$node")" != "$device:$app_uid" ]; then
    rm -f "$node"
fi
if absent "$node"; then
    # Stage in a root-only directory on the same filesystem. Keep an
    # independent hard link as the receipt. Publishing cannot overwrite a
    # concurrent provider, and an interrupted grant always has an owner.
    if absent "$dir/grant"; then
        absent "$owned" || finish ACCESS
        printf 'luge-grant-v1' > "$dir/grant"
    fi
    if absent "$owned"; then mkdir "$owned" || finish ACCESS; fi
    trusted "$owned" && [ "$(stat -c %a "$owned")" = 700 ] || finish ACCESS
    if ! absent "$anchor"; then anchor_ok || finish ACCESS; rm -f "$anchor"; fi
    mknod -m 600 "$anchor" c 10 "$minor" || finish ACCESS
    chown "$app_uid" "$anchor" || finish ACCESS
    ln "$anchor" "$node" || finish ACCESS
fi
ours && [ "$(stat -c '%t:%T:%u' "$node")" = "$device:$app_uid" ] &&
    [ "$(stat -c %a "$node")" = 600 ] || finish ACCESS
mark "$operation.ready"
finish READY
