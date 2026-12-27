#!/bin/sh
# moon-station-admin: the root commands the terminal runs on its station.
#
# The administrator logs in by key only and runs sudo without a password (bootstrap.sh, decided
# 2026-09-30); this file is the station's own vocabulary on top of that — the commands every
# terminal version agrees on — not a limit on what the administrator may do. Nothing here
# changes who logs in, the unit, sudo, or any path outside the station's own.
set -eu
umask 077

HELPER_VERSION=2
BIN=/opt/moon-station/bin/moon-station
CONF=/etc/moon-station/station.toml
# A completed removal revokes in-flight writes from other terminals until explicit setup.
REMOVED=/etc/moon-station/removed
CREDS=/etc/moon-station/creds
DROPIN_DIR=/etc/systemd/system/moon-station.service.d
DROPIN=$DROPIN_DIR/credentials.conf
# The bot token's credential, beside the cores' keys.
TOKEN=telegram-token
# The OpenAI tunnel key's credential: the station polls OpenAI with it for ChatGPT's requests.
TUNNEL_KEY=openai-tunnel-key
# The bot's pairing (chats, owner, access): the station's own state, in its data root.
PAIRING=/var/lib/moon-station/telegram.json
MCP_AUTH=/var/lib/moon-station/mcp-auth.json
# The USDT valuation cache, the station's own file once written.
VALUATION=/var/lib/moon-station/valuation.sqlite
# The running station's control API (moon_core::station_api), in its runtime directory.
API_SOCKET=/run/moon-station/api.sock
UNIT=moon-station.service
# How long a station just (re)started must stay up to count as healthy: longer than its slowest
# start-up check (the report replica's integrity pass, ~11 s on 1 vCPU).
HEALTH_S=30
# The last update's or rollback's own output, so its verdict survives a dropped SSH connection;
# `status` reports its last line — `update=running` / `rollback=running` while one is under way.
UPDATE_LOG=/opt/moon-station/update.log
# Where `update-from-release` has the installed binary download the latest release: under
# /opt/moon-station, which only root writes.
RELEASE_DIR=/opt/moon-station/release
# The station's request for an update from its bot (moon-station-update.path watches it).
UPDATE_REQUEST=/var/lib/moon-station/update.request
# The last update's verdict with its time, for the station to show in its status.
UPDATE_RESULT=/var/lib/moon-station/update.result
LOCK=/run/moon-station-admin.lock
# The server's own Linux packages. Root's record of them (state and journal) lives where only
# root writes; a copy goes to the station's data root for its bot, and `status` prints it for the
# terminal. bootstrap.sh's `helper` step installs the timer and units that run the `linux-*`
# commands, and the APT policy that leaves package installs to them alone.
LINUX_DIR=/opt/moon-station/linux
LINUX_STATE=$LINUX_DIR/state
LINUX_JOURNAL=$LINUX_DIR/journal
# The user's choice: `auto=yes|no` (critical updates installed at night) and `hour=0..23`, server
# time. Absent: on, at 04.
LINUX_CONF=/etc/moon-station/linux.conf
LINUX_PUBLISHED=/var/lib/moon-station/linux-update.state
# The bot's "Update Linux": the station writes the revision its chat was shown; a path unit runs
# `linux-request` on it.
LINUX_REQUEST=/var/lib/moon-station/linux-update.request
# Its own lock: an installation takes minutes and must not hold the station's commands back.
LINUX_LOCK=/run/moon-station-linux.lock
LINUX_WORK=moon-station-linux.service
# Written by bootstrap.sh with the units: APT's own daily unattended upgrade off, so packages are
# installed only by these commands (at the user's hour, or when asked).
LINUX_POLICY=/etc/apt/apt.conf.d/99zz-moon-station
# A MoonBot core on this server runs its own Linux maintenance (`moonbot-linux-update`), which
# owns APT there; the station then installs nothing itself.
MOONBOT_LINUX=/var/lib/moonbot-linux-update/state.json
# What the distribution leaves when an installed package needs a reboot, and this boot's id.
LINUX_REBOOT_REQUIRED=/run/reboot-required
LINUX_BOOT_ID=/proc/sys/kernel/random/boot_id
LINUX_DEFAULT_HOUR=4
# How many journal lines are kept, and how many `status` and the published copy carry.
LINUX_JOURNAL_KEEP=200
LINUX_EVENTS_SHOWN=20
# A daily look: a check older than this is repeated by the hourly tick.
LINUX_CHECK_EVERY_S=72000
# A reboot asked for that has not happened after this long is a failure, not a wait.
LINUX_REBOOT_WAIT_S=1800
# How long one apt-get of the Linux commands waits for another one to let go of apt's locks: an
# apt-get from the image's first boot, or one the user runs by hand (apt_get).
APT_LOCK_WAIT_S=600

die() {
    echo "error: $*" >&2
    exit 1
}

[ "$(id -u)" -eq 0 ] || die "run it through sudo"

# One changing command at a time: two updates, or an update and a rollback, would restart and
# judge each other's binary.
lock() {
    exec 9>"$LOCK"
    flock -n 9 || die "another station command is running"
}

# The same lock, waited for: a short write that only has to come after the command holding it.
lock_wait() {
    exec 9>"$LOCK"
    flock -w 30 9 || die "another station command is running"
}

# The same lock, waited for as long as an update may take: a request from the bot's chat that
# comes during another update runs after it, rather than being dropped.
lock_wait_long() {
    exec 9>"$LOCK"
    flock -w 600 9 || die "another station command has run for ten minutes"
}

# Called under the same lock as removal, before any credential/config write or service start.
# A preflight on another SSH connection cannot provide this guarantee.
require_station() {
    if [ -f "$REMOVED" ]; then
        echo "station=removed"
        die "station was removed; run setup again"
    fi
}

valid_uid() {
    case "$1" in
    '' | 0 | *[!0-9]*) return 1 ;;
    esac
    [ "${#1}" -le 20 ]
}

# The unit loads exactly the credentials that exist, each under its own name.
write_dropin() {
    tmp=$(mktemp)
    echo "[Service]" >"$tmp"
    for f in "$CREDS"/core-*.cred "$CREDS/$TOKEN.cred" "$CREDS/$TUNNEL_KEY.cred"; do
        [ -e "$f" ] || continue
        echo "LoadCredentialEncrypted=$(basename "$f" .cred):$f" >>"$tmp"
    done
    install -d -m 755 "$DROPIN_DIR"
    if [ -f "$DROPIN" ] && cmp -s "$tmp" "$DROPIN"; then
        rm -f "$tmp"
    else
        install -m 644 "$tmp" "$DROPIN"
        rm -f "$tmp"
        systemctl daemon-reload
    fi
}

# put-cred <uid>; stdin: the core key. Encrypted straight from stdin: the key is never a file.
cmd_put_cred() {
    uid=${1:-}
    valid_uid "$uid" || die "not a core uid: $uid"
    tmp="$CREDS/.core-$uid.new"
    systemd-creds encrypt --name="core-$uid" - "$tmp"
    mv -f "$tmp" "$CREDS/core-$uid.cred"
    write_dropin
    echo "cred=core-$uid"
}

cmd_drop_cred() {
    uid=${1:-}
    valid_uid "$uid" || die "not a core uid: $uid"
    rm -f "$CREDS/core-$uid.cred"
    write_dropin
    echo "dropped=core-$uid"
}

# put-token; stdin: the bot token. Encrypted straight from stdin, like a core key.
cmd_put_token() {
    tmp="$CREDS/.$TOKEN.new"
    systemd-creds encrypt --name="$TOKEN" - "$tmp"
    mv -f "$tmp" "$CREDS/$TOKEN.cred"
    write_dropin
    echo "cred=$TOKEN"
}

# get-token: decrypted directly to the admin SSH channel, never a plaintext file.
cmd_get_token() {
    [ -f "$CREDS/$TOKEN.cred" ] || die "no bot token"
    systemd-creds decrypt --name="$TOKEN" "$CREDS/$TOKEN.cred" -
}

# get-pairing: the same Access the station reads, including a never-paired bot.
cmd_get_pairing() {
    if [ -f "$PAIRING" ]; then
        cat "$PAIRING"
    else
        printf '{}\n'
    fi
}

# The journal belongs to the stopped sender. A clean stop folds receipts into the snapshot.
cmd_stopped_pairing() {
    [ "$(systemctl is-active "$UNIT" || true)" = inactive ] || die "station not stopped"
    notify="${PAIRING%.json}_notify.json"
    if [ -s "${notify%.json}.receipts" ]; then
        echo "notifications=pending"
        return
    fi
    if [ "${1:-}" = queue ]; then
        python3 - "$notify" <<'PY'
import json, sys
try:
    with open(sys.argv[1], encoding="utf-8") as stream:
        pending = json.load(stream).get("outbox", []) != []
except FileNotFoundError:
    pending = False
print("notifications=pending" if pending else "notifications=clear")
PY
        return
    fi
    printf '['
    cmd_get_pairing
    printf ','
    if [ -f "$notify" ]; then cat "$notify"; else printf '{}'; fi
    printf ']\n'
}

cmd_drop_token() {
    rm -f "$CREDS/$TOKEN.cred"
    write_dropin
    echo "dropped=$TOKEN"
}

# put-tunnel-key; stdin: the OpenAI tunnel key. Encrypted straight from stdin, like the bot token,
# and never read back: the terminal has no use for it once the station holds it.
cmd_put_tunnel_key() {
    tmp="$CREDS/.$TUNNEL_KEY.new"
    systemd-creds encrypt --name="$TUNNEL_KEY" - "$tmp"
    mv -f "$tmp" "$CREDS/$TUNNEL_KEY.cred"
    write_dropin
    echo "cred=$TUNNEL_KEY"
}

cmd_drop_tunnel_key() {
    rm -f "$CREDS/$TUNNEL_KEY.cred"
    write_dropin
    echo "dropped=$TUNNEL_KEY"
}

# get-config: station.toml as it is, so a change to one section keeps the others. It carries no
# key: put-config refuses one.
cmd_get_config() {
    [ -f "$CONF" ] || die "no station.toml"
    cat "$CONF"
}

# put-config [base]; stdin: station.toml. With <base> — the sha256 of the file the caller read, or
# `none` for no file yet — it is written only while the file is still that one, so what another
# terminal wrote in between is not overwritten: `config=changed`, exit 3, and the caller reads it
# again. Without it (a terminal older than this helper, which still takes it for its own) it is
# written as it comes. Replaced in one rename: a reader never sees half a file. Refused if it
# carries a key: keys live in credentials only.
cmd_put_config() {
    base=${1:-}
    tmp=$(mktemp)
    cat >"$tmp"
    grep -q '^\[\[core\]\]' "$tmp" || {
        rm -f "$tmp"
        die "station.toml lists no [[core]]"
    }
    if grep -Eq '^[[:space:]]*key[[:space:]]*=' "$tmp"; then
        rm -f "$tmp"
        die "station.toml must not carry a key"
    fi
    if [ -n "$base" ]; then
        now=none
        [ -f "$CONF" ] && now=$(sha256sum "$CONF" | cut -d' ' -f1)
        if [ "$now" != "$base" ]; then
            rm -f "$tmp"
            echo "config=changed"
            exit 3
        fi
    fi
    install -m 640 -o root -g moon-station "$tmp" "$CONF.new"
    mv -f "$CONF.new" "$CONF"
    rm -f "$tmp"
    echo "config=written"
}

# install-bin <sha256>; stdin: the binary. Checked before it replaces anything; the old one stays
# as .prev for a rollback.
cmd_install_bin() {
    want=${1:-}
    case "$want" in
    *[!0-9a-f]* | '') die "not a sha256: $want" ;;
    esac
    [ "${#want}" -eq 64 ] || die "not a sha256: $want"
    tmp="$BIN.new"
    cat >"$tmp"
    got=$(sha256sum "$tmp" | cut -d' ' -f1)
    if [ "$got" != "$want" ]; then
        rm -f "$tmp"
        die "sha256 mismatch: got $got"
    fi
    chmod 755 "$tmp" || die "chmod $tmp failed"
    if [ -f "$BIN" ]; then
        ln -f "$BIN" "$BIN.prev" || die "keeping the previous binary failed"
    fi
    mv -f "$tmp" "$BIN" || die "putting the new binary in place failed"
    echo "bin=$got"
}

# The station, just (re)started, stays up for $HEALTH_S seconds: active throughout, the same
# process, no restart by systemd (the unit restarts a crash after 5 s). Until the station has its
# API this is all a health check can see — not whether its cores connected.
healthy() {
    pid=$(systemctl show -p MainPID --value "$UNIT")
    restarts=$(systemctl show -p NRestarts --value "$UNIT")
    [ "$pid" != 0 ] || return 1
    i=0
    while [ "$i" -lt "$HEALTH_S" ]; do
        sleep 1
        i=$((i + 1))
        systemctl is-active --quiet "$UNIT" || return 1
        [ "$(systemctl show -p MainPID --value "$UNIT")" = "$pid" ] || return 1
        [ "$(systemctl show -p NRestarts --value "$UNIT")" = "$restarts" ] || return 1
    done
}

# Put .prev back, restart and check it. Fails when there is no .prev or it does not stay up. The
# .prev stays: a rollback that fails can be retried.
restore_prev() {
    [ -f "$BIN.prev" ] || die "no previous binary to roll back to"
    ln -f "$BIN.prev" "$BIN.back"
    mv -f "$BIN.back" "$BIN"
    systemctl restart "$UNIT"
    healthy || die "rolled back to $(sha256sum "$BIN" | cut -d' ' -f1), which does not stay up either"
    echo "rolled_back=$(sha256sum "$BIN" | cut -d' ' -f1)"
}

# update <sha256>; stdin: the binary. Installed as install-bin does; a station already enabled is
# restarted on it and must stay healthy, or the previous binary goes back and the update fails.
# One not enabled yet (the setup, before its cores) is only installed: `start` comes with them.
#
# The restart, the check and the rollback run detached (`finish-update`, its own session, its
# output in $UPDATE_LOG): a connection that drops during the minute they may take must not cut a
# rollback in half. This command waits for it and prints what it wrote.
cmd_update() {
    lock
    require_station
    echo "update=running" >"$UPDATE_LOG"
    install_and_restart "$@"
}

# The binary on stdin, checked against <sha256>, in place; then restarted and judged as `update`
# says. Under the lock, with `update=running` already in $UPDATE_LOG.
install_and_restart() {
    # Not a pipe: `sh` has no pipefail, and a refused binary must stop here.
    installed=$(cmd_install_bin "$@") || {
        echo "update=refused" >>"$UPDATE_LOG"
        exit 1
    }
    echo "$installed"
    if ! systemctl is-enabled --quiet "$UNIT"; then
        echo "health=not-started" | tee -a "$UPDATE_LOG"
        return
    fi
    # `update=running` stays the last line until the detached half writes its verdict.
    detached finish-update
}

# update-from-release: the latest release's station binary, installed as `update` installs one.
# The installed binary finds the release and downloads it (`moon-station release-fetch`: GitHub's
# immutable release, its SHA-256 digest — the terminal updater's own rules); nothing the station
# could write chooses it. Started by moon-station-update.service when the station files its
# request from the bot's chat, or by the terminal's "Update the service". All of it runs detached,
# the download too: a dropped connection leaves a verdict, not `update=running`.
cmd_update_from_release() {
    lock_wait_long
    require_station
    rm -f "$UPDATE_REQUEST"
    # The watcher of the bot's requests up again, should it have stopped or failed: the terminal
    # runs this command when a request from the chat was never taken.
    systemctl reset-failed moon-station-update.path 2>/dev/null || true
    systemctl start moon-station-update.path 2>/dev/null || true
    echo "update=running" >"$UPDATE_LOG"
    detached finish-update-from-release
}

# finish-update-from-release: the detached half of `update-from-release`.
cmd_finish_update_from_release() {
    trap 'rm -rf "$RELEASE_DIR"; publish_verdict "update from release"' EXIT
    rm -rf "$RELEASE_DIR"
    # Its stdout only: why it failed goes to $UPDATE_LOG through stderr.
    found=$("$BIN" release-fetch --out "$RELEASE_DIR/moon-station") || {
        echo "update=failed: the installed station could not fetch the latest release (the lines above say why)"
        exit 1
    }
    case "$found" in
    release=current | release=unversioned)
        echo "update=none $found"
        return
        ;;
    esac
    sha=$(printf '%s\n' "$found" | sed -n 's/^release=v[0-9.]* sha256=\([0-9a-f]\{64\}\)$/\1/p')
    if [ -z "$sha" ]; then
        echo "update=failed: unexpected answer from release-fetch: $found"
        exit 1
    fi
    echo "$found"
    cmd_install_bin "$sha" <"$RELEASE_DIR/moon-station" || {
        echo "update=refused"
        exit 1
    }
    if ! systemctl is-enabled --quiet "$UNIT"; then
        echo "health=not-started"
        return
    fi
    cmd_finish_update
}

# rollback: the previous binary back, by hand — detached like an update.
cmd_rollback() {
    lock
    require_station
    echo "rollback=running" >"$UPDATE_LOG"
    detached finish-rollback
}

# Run this helper's `$1` in a session of its own with its output appended to $UPDATE_LOG, wait,
# and print what it wrote; fail when it failed.
detached() {
    from=$(wc -l <"$UPDATE_LOG")
    rc=0
    setsid -w "$0" "$1" >>"$UPDATE_LOG" 2>&1 </dev/null || rc=$?
    tail -n +"$((from + 1))" "$UPDATE_LOG"
    [ "$rc" -eq 0 ] || exit "$rc"
}

# `<UTC time> <what>: <last line of $UPDATE_LOG>` where the station reads it: its status says how
# the last update or rollback ended — the chat that pressed "Update" learns it there. Called by
# the detached half as it exits, so a caller that went away does not leave an older verdict.
# Best-effort: a verdict that cannot be left does not fail the update.
publish_verdict() {
    [ -d "$(dirname "$UPDATE_RESULT")" ] || return 0
    tmp=$(mktemp) || return 0
    printf '%s %s: %s\n' "$(date -u +%Y-%m-%dT%H:%MZ)" "$1" "$(tail -n1 "$UPDATE_LOG")" >"$tmp"
    install -m 600 -o moon-station -g moon-station "$tmp" "$UPDATE_RESULT" || true
    rm -f "$tmp"
}

# finish-update: the detached half of `update`.
cmd_finish_update() {
    systemctl restart "$UNIT"
    if healthy; then
        echo "health=ok"
        return
    fi
    echo "health=failed"
    restore_prev
    die "the new binary did not stay up; the previous one is back"
}

# finish-rollback: the detached half of `rollback`.
cmd_finish_rollback() {
    restore_prev
    echo "health=ok"
}

cmd_status() {
    echo "helper_version=$HELPER_VERSION"
    echo "active=$(systemctl is-active "$UNIT" 2>/dev/null || true)"
    echo "enabled=$(systemctl is-enabled "$UNIT" 2>/dev/null || true)"
    if [ -f "$BIN" ]; then
        echo "bin=yes"
    else
        echo "bin=none"
    fi
    [ -f "$CONF" ] && echo "config=yes" || echo "config=no"
    creds=$( (cd "$CREDS" && ls core-*.cred 2>/dev/null | sed 's/\.cred$//' | tr '\n' ' ') || true)
    echo "creds=${creds% }"
    [ -f "$CREDS/$TOKEN.cred" ] && echo "token=yes" || echo "token=no"
    [ -f "$PAIRING" ] && echo "pairing=yes" || echo "pairing=no"
    [ -f "$VALUATION" ] && echo "valuation=yes" || echo "valuation=no"
    [ -S "$API_SOCKET" ] && echo "api=yes" || echo "api=no"
    echo "config_cas=yes"
    echo "update_path=$(systemctl is-active moon-station-update.path 2>/dev/null || true)"
    # Retain the capability lines understood by earlier terminals.
    echo "release_update=yes"
    echo "bot_return=yes"
    echo "remove_station=yes"
    echo "removal_guard=yes"
    echo "bot_settings_merge=yes"
    echo "bot_notifications=yes"
    # put-tunnel-key / drop-tunnel-key, and the tunnel key among the unit's credentials.
    echo "tunnel_key_store=yes"
    # linux-tick/-update/-request/-auto and the `linux.*` lines below.
    echo "linux_update=yes"
    # Config-field support belongs to the installed binary, not this independently upgraded helper.
    core_endpoint_override=no
    mcp_https=no
    mcp_tunnel=no
    # The bot languages the installed binary parses; "none" for one that predates the list.
    languages=none
    if [ -x "$BIN" ] && capabilities=$("$BIN" capabilities 2>/dev/null); then
        listed=$(printf '%s\n' "$capabilities" | sed -n 's/^languages=//p' | head -n 1)
        case "$listed" in
            '' | *[!a-z,]*) ;;
            *) languages=$listed ;;
        esac
        if printf '%s\n' "$capabilities" | grep -qx 'core_endpoint_override=yes'; then
            core_endpoint_override=yes
        fi
        if printf '%s\n' "$capabilities" | grep -qx 'mcp_https=yes'; then
            mcp_https=yes
        fi
        if printf '%s\n' "$capabilities" | grep -qx 'mcp_tunnel=yes'; then
            mcp_tunnel=yes
        fi
    fi
    echo "core_endpoint_override=$core_endpoint_override"
    echo "mcp_https=$mcp_https"
    echo "mcp_tunnel=$mcp_tunnel"
    echo "languages=$languages"
    [ -s "$UPDATE_LOG" ] && echo "last_update=$(tail -n1 "$UPDATE_LOG")"
    linux_lines
    return 0
}

# put-pairing; stdin: telegram.json — the chats, owner and access a terminal hands over with its
# bot. The station owns the file and rewrites it on every /pair, so it is written with the station
# stopped; the caller starts it again. Merge bot preferences here, on the station, so a terminal
# that predates a field cannot erase it during transfer. Python is installed by bootstrap.
cmd_put_pairing() {
    tmp=$(mktemp)
    cat >"$tmp"
    if ! python3 - "$tmp" <<'PY'
"""Reject invalid incoming pairing data before stopping the station."""
import json
import sys

with open(sys.argv[1], encoding="utf-8") as stream:
    incoming = json.load(stream)
if not isinstance(incoming, dict):
    raise TypeError("telegram.json is not a JSON object")
if incoming.get("bot") is not None and not isinstance(incoming["bot"], dict):
    raise TypeError("bot settings are not a JSON object")
if not isinstance(incoming.get("notification_chats", {}), dict):
    raise TypeError("chat notifications are not an object")
PY
    then
        rm -f "$tmp"
        die "invalid incoming bot settings"
    fi
    systemctl stop "$UNIT"
    merged=$(mktemp)
    notify="${PAIRING%.json}_notify.json"
    rules=$(mktemp)
    if ! python3 - "$PAIRING" "$tmp" "$merged" "$notify" "$rules" <<'PY'
"""Merge supplied top-level bot keys into stopped-station state before writing the new pairing."""
import json
import os
import sys

current_path, incoming_path, output_path, notify, rules = sys.argv[1:]
with open(incoming_path, encoding="utf-8") as stream:
    incoming = json.load(stream)
if not isinstance(incoming, dict):
    raise TypeError("telegram.json is not a JSON object")
current = {}
if os.path.exists(current_path):
    with open(current_path, encoding="utf-8") as stream:
        current = json.load(stream)
    if not isinstance(current, dict):
        raise TypeError("stored telegram.json is not a JSON object")
bot = current.get("bot")
if bot is None:
    bot = {}
update = incoming.get("bot")
if not isinstance(bot, dict) or (update is not None and not isinstance(update, dict)):
    raise TypeError("bot settings are not a JSON object")
if update is not None:
    bot.update(update)
if bot or update is not None or "bot" in current:
    incoming["bot"] = bot
if "notification_chats" in incoming:
    # Replace even an empty chat map. A subsequent bot must not inherit earlier rules.
    try:
        with open(notify, encoding="utf-8") as stream:
            snapshot = json.load(stream)
    except FileNotFoundError:
        snapshot = {}
    receipts = os.path.splitext(notify)[0] + ".receipts"
    if snapshot.get("outbox", []) != [] or os.path.exists(receipts) and os.path.getsize(receipts):
        raise ValueError("pending notifications on the station")
    snapshot["chats"] = incoming.pop("notification_chats")
    with open(rules, "w", encoding="utf-8") as stream:
        json.dump(snapshot, stream)
        stream.flush()
        os.fsync(stream.fileno())
with open(output_path, "w", encoding="utf-8") as stream:
    json.dump(incoming, stream)
    stream.flush()
    os.fsync(stream.fileno())
PY
    then
        rm -f "$tmp" "$merged" "$rules"
        die "could not merge bot settings"
    fi
    if [ -s "$rules" ]; then
        install -m 600 -o moon-station -g moon-station "$rules" "$notify.new"
        mv -f "$notify.new" "$notify"
    fi
    rm -f "$rules"
    install -m 600 -o moon-station -g moon-station "$merged" "$PAIRING.new"
    mv -f "$PAIRING.new" "$PAIRING"
    rm -f "$merged"
    rm -f "$tmp"
    echo "pairing=written"
}

# ctl; stdin: one API request (JSON) — relayed to the running station by its own binary, the
# reply printed as one JSON line. The station checks the request; this only carries it.
cmd_ctl() {
    [ -S "$API_SOCKET" ] || die "the station is not running (no $API_SOCKET)"
    exec "$BIN" ctl --socket "$API_SOCKET"
}

# put-valuation; stdin: the terminal's valuation.sqlite, gzipped — its cached USDT rates, so a new
# station does not ask the exchanges for years of minutes again. Written with the station stopped;
# the caller starts it. The station re-derives the values from its own replica.
cmd_put_valuation() {
    tmp=$(mktemp)
    gzip -dc >"$tmp" || {
        rm -f "$tmp"
        die "valuation.sqlite: not a gzip stream"
    }
    [ "$(head -c 15 "$tmp")" = "SQLite format 3" ] || {
        rm -f "$tmp"
        die "valuation.sqlite: not an SQLite database"
    }
    systemctl stop "$UNIT"
    install -m 600 -o moon-station -g moon-station "$tmp" "$VALUATION"
    rm -f "$tmp" "$VALUATION-wal" "$VALUATION-shm"
    echo "valuation=written $(stat -c %s "$VALUATION")"
}

# drop-pairing: the chats of a bot taken off the station, so the next bot starts unpaired.
cmd_drop_pairing() {
    rm -f "$PAIRING"
    echo "dropped=pairing"
}

# Remove only material that can trade or act as the bot, after all station processes stop.
# Keep the administrator, authorized keys and SSH configuration for key-only access.
cmd_remove_station() {
    lock
    systemctl disable --now moon-station-update.path
    systemctl stop moon-station-update.service
    systemctl disable --now "$UNIT"
    if systemctl cat moon-station-https.service >/dev/null 2>&1; then
        systemctl disable --now moon-station-https.service
    fi
    # Publish revocation before deleting anything; failed deletions remain retryable, and no
    # other terminal can put a credential back after this lock is released.
    : >"$REMOVED"
    rm -f "$CREDS"/core-*.cred "$CREDS"/.core-*.new \
        "$CREDS/$TOKEN.cred" "$CREDS/.$TOKEN.new" \
        "$CREDS/$TUNNEL_KEY.cred" "$CREDS/.$TUNNEL_KEY.new" \
        "$PAIRING" "$PAIRING.new" "$PAIRING.tmp" "$PAIRING".tmp.* "$CONF" "$CONF.new" "$UPDATE_REQUEST" \
        "$MCP_AUTH" "$MCP_AUTH.tmp" "$MCP_AUTH".tmp.*
    write_dropin
    # Last, once nothing holds a secret: the server's packages go back to the distribution's own
    # care — no hourly look, no bot request, and the policy that held APT's own periodic upgrade
    # off is gone (where the distribution ships unattended-upgrades, it runs again). An
    # installation under way is left to finish. Units a helper never installed are
    # not a failed removal.
    systemctl disable --now moon-station-linux.timer moon-station-linux-request.path ||
        true
    rm -f "$LINUX_POLICY" "$LINUX_REQUEST" "$LINUX_PUBLISHED"
    echo "removed=yes"
}

cmd_logs() {
    lines=${1:-100}
    case "$lines" in
    '' | *[!0-9]*) die "not a line count: $lines" ;;
    esac
    [ "$lines" -le 5000 ] || lines=5000
    journalctl -u "$UNIT" -n "$lines" --no-pager -o short-iso
}

# --- The server's Linux packages -----------------------------------------------------------------
#
# The state is `key=value` lines under $LINUX_DIR. Every change raises `revision`: the terminal and
# the bot act only against the revision their user was shown. `phase` is idle, installing,
# rebooting, done or failed; `count` is -1 until the first check. The journal is
# `<unix time> <event> [detail]` lines; the events are checked, check_failed, install (who asked:
# auto, terminal or bot), installed (how many packages), reboot, rebooted, done, failed and auto
# (the user's choice changed).

# The state's keys besides `revision`, in the order they are written.
LINUX_KEYS='phase count critical checked check_error detail boot since auto_day'

# Who installs this server's packages: `station`; `moonbot` when a MoonBot core's own maintenance
# owns APT here; `none` without APT (not Debian or Ubuntu).
linux_owner() {
    if [ -e "$MOONBOT_LINUX" ]; then
        echo moonbot
    elif command -v apt-get >/dev/null 2>&1; then
        echo station
    else
        echo none
    fi
}

# One linux-* command at a time, on file descriptor 8. Every command it runs gets `8>&-`, so a
# daemon a package script starts cannot keep the lock after the command ends.
linux_lock_try() {
    exec 8>"$LINUX_LOCK"
    flock -n 8
}

# The same lock, waited for up to $1 seconds.
linux_lock_wait() {
    exec 8>"$LINUX_LOCK"
    flock -w "$1" 8
}

# apt_get <apt-get arguments>: apt-get, waiting out another apt-get that holds one of apt's locks
# until $apt_deadline (seconds since the epoch, set by the caller). `DPkg::Lock::Timeout` waits for
# dpkg's lock only; the package lists' lock (`update`) and the archives' lock (a download) are
# taken in one try, and a held one fails at once with "Could not get lock" — retried here every
# 5 s, with what is left of the budget handed to apt for dpkg's lock. Any other failure, or a lock
# still held at the deadline, fails with apt's own words and exit status. apt's output goes where
# the caller sends it; the wait is told on stderr: `apt_wait=<apt's line>` when it begins and
# `apt_wait=over after <n> s` when it ends. bootstrap.sh, moon-station-admin.sh and
# moonbot-move.sh each carry this function, as each runs on its own; a test keeps them equal.
apt_get() {
    apt_err=$(mktemp)
    apt_waited=
    while :; do
        apt_left=$((apt_deadline - $(date +%s)))
        [ "$apt_left" -ge 1 ] || apt_left=1
        LC_ALL=C apt-get -o DPkg::Lock::Timeout="$apt_left" "$@" 2>"$apt_err" && apt_rc=0 || apt_rc=$?
        if [ "$apt_rc" -eq 0 ]; then
            [ -z "$apt_waited" ] || echo "apt_wait=over after $(($(date +%s) - apt_waited)) s" >&2
            cat "$apt_err" >&2
            rm -f "$apt_err"
            return 0
        fi
        if ! grep -q 'Could not get lock' "$apt_err"; then
            cat "$apt_err" >&2
            rm -f "$apt_err"
            return "$apt_rc"
        fi
        if [ "$(date +%s)" -ge "$apt_deadline" ]; then
            cat "$apt_err" >&2
            rm -f "$apt_err"
            if [ -n "$apt_waited" ]; then
                echo "error: another apt-get still held apt's lock after $(($(date +%s) - apt_waited)) s" >&2
            fi
            return "$apt_rc"
        fi
        if [ -z "$apt_waited" ]; then
            apt_waited=$(date +%s)
            echo "apt_wait=$(grep -m 1 'Could not get lock' "$apt_err")" >&2
        fi
        sleep 5
    done
}

# A key's value when the state has none.
linux_default() {
    case "$1" in
    phase) echo idle ;;
    count) echo -1 ;;
    revision | critical | checked | since) echo 0 ;;
    esac
}

# A value of the state, or its default.
linux_get() {
    value=
    if [ -f "$LINUX_STATE" ]; then
        value=$(sed -n "s/^$1=//p" "$LINUX_STATE" | head -n 1)
    fi
    if [ -n "$value" ]; then
        echo "$value"
    else
        linux_default "$1"
    fi
}

# A value of the user's choice, or its default: on, at $LINUX_DEFAULT_HOUR.
linux_conf() {
    value=
    if [ -f "$LINUX_CONF" ]; then
        value=$(sed -n "s/^$1=//p" "$LINUX_CONF" | head -n 1)
    fi
    case "$1:$value" in
    auto:yes | auto:no | hour:[0-9] | hour:1[0-9] | hour:2[0-3]) echo "$value" ;;
    auto:*) echo yes ;;
    hour:*) echo "$LINUX_DEFAULT_HOUR" ;;
    esac
}

# Free text made one bounded line, for a state value or a journal detail.
linux_line() {
    printf '%s' "$1" | tr '\r\n\t' '   ' | cut -c1-300
}

# The state's directory, root's alone. Its parent is the binary's, which the station's account must
# traverse: made 755 here as the setup's service step makes it, never left to this file's umask.
linux_dir() {
    install -d -m 755 -o root -g root "$(dirname "$LINUX_DIR")"
    install -d -m 700 -o root -g root "$LINUX_DIR"
}

# The state with the given `key=value` pairs changed and its revision raised, then published.
linux_put() {
    linux_dir
    revision=$(linux_get revision)
    case "$revision" in
    '' | *[!0-9]*) revision=0 ;;
    esac
    tmp=$(mktemp "$LINUX_DIR/.state.XXXXXX")
    for key in $LINUX_KEYS; do
        value=$(linux_get "$key")
        for pair in "$@"; do
            case "$pair" in
            "$key="*) value=$(linux_line "${pair#*=}") ;;
            esac
        done
        printf '%s=%s\n' "$key" "$value"
    done >"$tmp"
    printf 'revision=%s\n' "$((revision + 1))" >>"$tmp"
    mv -f "$tmp" "$LINUX_STATE"
    linux_publish
}

# One journal line, then published. The oldest lines go past $LINUX_JOURNAL_KEEP.
linux_event() {
    linux_dir
    printf '%s %s %s\n' "$(date +%s)" "$1" "$(linux_line "${2:-}")" >>"$LINUX_JOURNAL"
    if [ "$(wc -l <"$LINUX_JOURNAL")" -gt "$LINUX_JOURNAL_KEEP" ]; then
        tmp=$(mktemp "$LINUX_DIR/.journal.XXXXXX")
        tail -n "$LINUX_JOURNAL_KEEP" "$LINUX_JOURNAL" >"$tmp"
        mv -f "$tmp" "$LINUX_JOURNAL"
    fi
    linux_publish
}

# What the terminal and the bot read, as `linux.<key>=<value>` lines: who owns the packages and,
# when the station does, its state, the user's choice, whether a reboot is pending, the server's
# zone (`<abbreviation> <offset>`, the hour is in it) and the journal's last lines.
linux_lines() {
    owner=$(linux_owner)
    echo "linux.owner=$owner"
    [ "$owner" = station ] || return 0
    for key in revision $LINUX_KEYS; do
        echo "linux.$key=$(linux_get "$key")"
    done
    echo "linux.auto=$(linux_conf auto)"
    echo "linux.hour=$(linux_conf hour)"
    if [ -e "$LINUX_REBOOT_REQUIRED" ]; then
        echo "linux.reboot=yes"
    else
        echo "linux.reboot=no"
    fi
    echo "linux.zone=$(date +%Z) $(date +%z)"
    if [ -f "$LINUX_JOURNAL" ]; then
        tail -n "$LINUX_EVENTS_SHOWN" "$LINUX_JOURNAL" | sed 's/^/linux.event=/'
    fi
}

# The copy the station reads for its bot, owned by it and replaced in one rename. Best-effort: no
# station data root yet, or a write that fails, does not fail the command that changed the state.
linux_publish() {
    [ -d "$(dirname "$LINUX_PUBLISHED")" ] || return 0
    tmp=$(mktemp) || return 0
    if linux_lines >"$tmp" &&
        install -m 600 -o moon-station -g moon-station "$tmp" "$LINUX_PUBLISHED.new"; then
        mv -f "$LINUX_PUBLISHED.new" "$LINUX_PUBLISHED" || true
    fi
    rm -f "$tmp"
}

# Look for updates: the package lists refreshed, the upgrade simulated. `critical` counts what
# comes from a security pocket (`<release>-security`, as Ubuntu and Debian both name it). A
# changed result goes into the journal; the same one again does not.
#
# The pocket is read from the origin (`<archive>/<release>-security`), never from the package name:
# `debian-security-support` is no security fix. A failed installation whose packages are all in
# now (fixed by hand) goes back to idle, so its red line does not outlive the cause.
linux_check() {
    err=$(mktemp)
    sim=$(mktemp)
    apt_deadline=$(($(date +%s) + APT_LOCK_WAIT_S))
    if ! apt_get -q update >/dev/null 2>"$err" 8>&-; then
        why=$(tail -n 2 "$err")
        rm -f "$err" "$sim"
        linux_check_failed "apt-get update: $why"
        return 1
    fi
    if ! LC_ALL=C apt-get -s -q -o Debug::NoLocking=1 --with-new-pkgs upgrade \
        >"$sim" 2>"$err" 8>&-; then
        why=$(tail -n 2 "$err")
        rm -f "$err" "$sim"
        linux_check_failed "apt-get upgrade: $why"
        return 1
    fi
    count=$(grep -c '^Inst ' "$sim" || true)
    critical=$(grep '^Inst ' "$sim" | grep -c -E '/[^ ,/]*-security[], )]' || true)
    rm -f "$err" "$sim"
    before="$(linux_get count) $(linux_get critical) $(linux_get check_error)"
    phase=$(linux_get phase)
    if [ "$phase" = failed ] && [ "$count" -eq 0 ] && [ ! -e "$LINUX_REBOOT_REQUIRED" ]; then
        phase=idle
    fi
    linux_put count="$count" critical="$critical" checked="$(date +%s)" check_error= \
        phase="$phase"
    if [ "$before" != "$count $critical " ]; then
        linux_event checked "$count $critical"
    fi
}

# A check that failed ($1: why): its words kept beside the last good counts, which stay. The same
# failure again — an offline server, every hour — neither raises the revision (an "Update Linux"
# pressed on the state before stays valid) nor fills the journal.
linux_check_failed() {
    why=$(linux_line "$1")
    if [ "$why" != "$(linux_get check_error)" ]; then
        linux_put check_error="$why"
        linux_event check_failed "$why"
    else
        # Unchanged, but the bot's copy may be gone (a removal, a data root made since).
        linux_publish
    fi
}

# Every available upgrade installed, new dependencies included, nothing removed, the
# configuration files the user changed kept. needrestart (Ubuntu) restarts the services that hold
# replaced libraries on its own; what only a reboot applies leaves /run/reboot-required.
linux_upgrade() {
    export LC_ALL=C DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=a
    # Each apt-get gets its own wait (apt_get): this runs in its own unit, under no terminal's
    # deadline.
    apt_deadline=$(($(date +%s) + APT_LOCK_WAIT_S))
    apt_get -q update 8>&- || return 1
    set -- -q -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold \
        --with-new-pkgs upgrade
    apt_deadline=$(($(date +%s) + APT_LOCK_WAIT_S))
    apt_get "$@" 8>&- && return 0
    # An installation cut short (a lost server, a killed unit) leaves dpkg half-configured.
    dpkg --force-confdef --force-confold --configure -a 8>&- || return 1
    apt_deadline=$(($(date +%s) + APT_LOCK_WAIT_S))
    apt_get "$@" 8>&-
}

# Mark an installation begun, journal who asked, start the work unit. Under the Linux lock: the
# unit waits for it, so it starts once this command has finished writing. $2, when given, is the
# day an automatic installation ran, so one night installs once.
linux_begin() {
    if [ -n "${2:-}" ]; then
        linux_put phase=installing detail= auto_day="$2"
    else
        linux_put phase=installing detail=
    fi
    linux_event install "$1"
    systemctl start --no-block "$LINUX_WORK" 8>&-
}

# Refuse a start: `linux=<token>` on stdout for the terminal, and for the bot, which reads no
# stdout, a `refused <token>` journal line its chat is told about. $1: who asked, $2: the token,
# $3: why, in words.
linux_refuse() {
    echo "linux=$2"
    if [ "$1" = bot ]; then
        linux_event refused "$2"
    fi
    die "$3"
}

# Begin an installation the user asked for ($2: terminal or bot), against revision $1, the one
# they were shown: a state that moved since is refused, to be read again. The first stdout line
# says what happened (`linux=started|busy|stale|nothing|not-owner`).
linux_start() {
    # The daily check holds the lock through `apt-get update`, usually seconds: wait it out, within
    # the terminal's step deadline (120 s), rather than answer busy. A check that is itself waiting
    # for another apt-get (apt_get, up to APT_LOCK_WAIT_S) answers busy: an installation started
    # then would wait for that same apt-get.
    if ! linux_lock_wait 90; then
        linux_refuse "$2" busy "another Linux command is running"
    fi
    if [ "$(linux_owner)" != station ]; then
        linux_refuse "$2" not-owner "this server's Linux updates are not the station's to install"
    fi
    case "$(linux_get phase)" in
    installing | rebooting)
        linux_refuse "$2" busy "a Linux update is already under way"
        ;;
    esac
    if [ "$1" != "$(linux_get revision)" ]; then
        linux_refuse "$2" stale "the Linux state changed; read it again"
    fi
    if [ "$(linux_get count)" -le 0 ] && [ ! -e "$LINUX_REBOOT_REQUIRED" ]; then
        linux_refuse "$2" nothing "there is nothing to install"
    fi
    linux_begin "$2"
    echo "linux=started"
}

# Reboot for what was installed. Waits out a station update's health check first (the station's
# own lock): a reboot under it would be judged as a binary that did not stay up.
linux_reboot() {
    exec 9>"$LOCK"
    flock -w 900 9 || true
    linux_put phase=rebooting detail= boot="$(cat "$LINUX_BOOT_ID")" \
        since="$(date +%s)"
    linux_event reboot
    systemctl reboot --no-block 8>&- 9>&-
}

# A reboot asked for: done once the server came back from it (another boot id), failed when it
# has not happened for $LINUX_REBOOT_WAIT_S.
linux_after_reboot() {
    if [ "$(cat "$LINUX_BOOT_ID")" != "$(linux_get boot)" ]; then
        linux_put phase=done boot= detail=
        linux_event rebooted
        linux_check || true
        return 0
    fi
    if [ "$(($(date +%s) - $(linux_get since)))" -gt "$LINUX_REBOOT_WAIT_S" ]; then
        linux_put phase=failed boot= detail="the server did not reboot"
        linux_event failed "the server did not reboot"
    fi
}

# linux-tick: the hourly look (moon-station-linux.timer, and once after every boot). It finishes
# a reboot, notices an installation that died, checks once a day, and at the user's hour, while
# their switch is on, installs when something critical waits — once a night.
cmd_linux_tick() {
    # Another linux-* command runs: the next tick comes within the hour.
    linux_lock_try || return 0
    if [ "$(linux_owner)" != station ]; then
        linux_publish
        return 0
    fi
    case "$(linux_get phase)" in
    rebooting)
        linux_after_reboot
        return 0
        ;;
    installing)
        # Started and waiting for this lock, or running: not dead.
        case "$(systemctl is-active "$LINUX_WORK" 8>&- || true)" in
        active | activating) ;;
        *)
            linux_put phase=failed detail="the installation was interrupted"
            linux_event failed "the installation was interrupted"
            ;;
        esac
        return 0
        ;;
    esac
    hour=$(date +%H)
    hour=${hour#0}
    today=$(date +%F)
    if [ "$(linux_conf auto)" = yes ] && [ "$hour" -eq "$(linux_conf hour)" ] &&
        [ "$(linux_get auto_day)" != "$today" ]; then
        # A check that fails tonight (a mirror down) leaves the last good counts: what was
        # critical then is installed now, and the installation's own `apt-get update` says
        # whether the mirror is back.
        linux_check || true
        if [ "$(linux_get critical)" -gt 0 ]; then
            linux_begin auto "$today"
        fi
        return 0
    fi
    # Never checked, checked a day ago, or the last check failed (a boot's first look may come
    # before the network): look now.
    if [ "$(linux_get checked)" -eq 0 ] ||
        [ "$(($(date +%s) - $(linux_get checked)))" -ge "$LINUX_CHECK_EVERY_S" ] ||
        [ -n "$(linux_get check_error)" ]; then
        linux_check || true
        return 0
    fi
    linux_publish
}

# linux-work: the installation, as moon-station-linux.service. Its whole output stays in that
# unit's journal; the state keeps its last lines when it fails.
cmd_linux_work() {
    linux_lock_wait 3600 || die "another Linux command has run for an hour"
    [ "$(linux_get phase)" = installing ] || return 0
    out=$(mktemp)
    if ! linux_upgrade >"$out" 2>&1; then
        cat "$out"
        why=$(tail -n 3 "$out")
        rm -f "$out"
        linux_put phase=failed detail="$why"
        linux_event failed "$why"
        exit 1
    fi
    cat "$out"
    installed=$(grep -c '^Setting up ' "$out" || true)
    rm -f "$out"
    linux_event installed "$installed"
    if [ -e "$LINUX_REBOOT_REQUIRED" ]; then
        linux_reboot
        return 0
    fi
    linux_put phase=done detail=
    linux_event done
    linux_check || true
}

# linux-update <revision>: the terminal's "Update Linux".
cmd_linux_update() {
    case "${1:-}" in
    '' | *[!0-9]*) die "not a revision: ${1:-}" ;;
    esac
    linux_start "$1" terminal
}

# linux-request: the bot's "Update Linux", through moon-station-linux-request.path. The station
# wrote the revision its chat was shown; the file goes whatever it holds. A link is not followed:
# the station's own account writes that directory.
cmd_linux_request() {
    if [ -L "$LINUX_REQUEST" ]; then
        rm -f "$LINUX_REQUEST"
        die "the Linux update request is a link"
    fi
    [ -f "$LINUX_REQUEST" ] || return 0
    revision=$(head -c 24 "$LINUX_REQUEST" | tr -cd '0-9')
    rm -f "$LINUX_REQUEST"
    [ -n "$revision" ] || die "the Linux update request names no revision"
    linux_start "$revision" bot
}

# linux-auto <yes|no> <hour>: the user's switch for critical updates at night, and its hour in
# server time.
#
# Not under the Linux lock: a check holds it through `apt-get update`, measured at minutes on a
# 1 vCPU server (its command-not-found database is rebuilt after every update), and a switch
# changes no package. Its own file is replaced in one rename, which the tick reads when it runs;
# the state and its revision stay as they are, so a pending "Update Linux" stays valid.
cmd_linux_auto() {
    case "${1:-}" in
    yes | no) ;;
    *) die "not yes or no: ${1:-}" ;;
    esac
    case "${2:-}" in
    [0-9] | 1[0-9] | 2[0-3]) ;;
    *) die "not an hour: ${2:-}" ;;
    esac
    [ -d "$(dirname "$LINUX_CONF")" ] || die "no station is set up on this server"
    tmp=$(mktemp)
    printf 'auto=%s\nhour=%s\n' "$1" "$2" >"$tmp"
    install -m 644 "$tmp" "$LINUX_CONF.new"
    mv -f "$LINUX_CONF.new" "$LINUX_CONF"
    rm -f "$tmp"
    linux_event auto "$1 $2"
    echo "linux.auto=$1"
    echo "linux.hour=$2"
}

cmd=${1:-}
[ "$#" -gt 0 ] && shift
case "$cmd" in
put-cred)
    lock_wait
    require_station
    cmd_put_cred "$@"
    ;;
drop-cred)
    lock_wait
    require_station
    cmd_drop_cred "$@"
    ;;
put-token)
    lock_wait
    require_station
    cmd_put_token
    ;;
drop-token)
    lock_wait
    require_station
    cmd_drop_token
    ;;
put-tunnel-key)
    lock_wait
    require_station
    cmd_put_tunnel_key
    ;;
drop-tunnel-key)
    lock_wait
    require_station
    cmd_drop_tunnel_key
    ;;
get-token) cmd_get_token ;;
get-pairing)
    if [ "${1:-}" = notifications ] || [ "${1:-}" = queue ]; then
        lock
        cmd_stopped_pairing "$1"
    else
        cmd_get_pairing
    fi
    ;;
get-config) cmd_get_config ;;
put-config)
    lock_wait
    require_station
    cmd_put_config "$@"
    ;;
install-bin)
    lock
    require_station
    cmd_install_bin "$@"
    ;;
update) cmd_update "$@" ;;
update-from-release) cmd_update_from_release ;;
rollback) cmd_rollback ;;
finish-update)
    trap 'publish_verdict update' EXIT
    cmd_finish_update
    ;;
finish-update-from-release) cmd_finish_update_from_release ;;
finish-rollback)
    trap 'publish_verdict rollback' EXIT
    cmd_finish_rollback
    ;;
# start: enabled for every boot, and (re)started so new credentials and config take effect. Every
# command that restarts or stops the station waits for no update: a restart in the middle of an
# update's health check would roll a good binary back.
start)
    lock
    require_station
    systemctl enable --quiet "$UNIT"
    systemctl restart "$UNIT"
    ;;
restart)
    lock
    require_station
    systemctl restart "$UNIT"
    ;;
# reload: station.toml again without a restart (SIGHUP) — for a changed tape window or a core
# taken out; a core added still needs `start` for its credential.
reload)
    lock
    require_station
    systemctl reload "$UNIT"
    ;;
stop)
    lock
    systemctl stop "$UNIT"
    ;;
status) cmd_status ;;
remove-station) cmd_remove_station ;;
logs) cmd_logs "$@" ;;
linux-tick) cmd_linux_tick ;;
linux-work) cmd_linux_work ;;
linux-update) cmd_linux_update "$@" ;;
linux-request) cmd_linux_request ;;
linux-auto) cmd_linux_auto "$@" ;;
put-pairing)
    lock
    require_station
    cmd_put_pairing
    ;;
ctl) cmd_ctl ;;
put-valuation)
    lock
    require_station
    cmd_put_valuation
    ;;
drop-pairing)
    lock
    cmd_drop_pairing
    ;;
*) die "unknown command: $cmd" ;;
esac
