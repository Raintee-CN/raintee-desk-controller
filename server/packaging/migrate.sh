#!/usr/bin/env bash
# Migrate a single existing LingKong Python systemd unit. No credentials in arguments.
set -euo pipefail
unit=lingkong-relay.service
timer=lingkong-rollback-v1
base=/opt/lingkong-relay
backup=/var/backups/lingkong-relay-1.0.0
service=/etc/systemd/system/$unit
bin=$base/lingkong-relay
old=$base/server.py

[[ $EUID == 0 && -d $base && ! -L $base && -f $service && ! -L $service ]]
exec 9>/run/lock/lingkong-relay-migrate.lock
flock -w 15 9

check_new() {
    systemctl is-active --quiet "$unit" &&
    [[ $(readlink "/proc/$(systemctl show -p MainPID --value "$unit")/exe") == "$bin" ]] &&
    cmp -s "$backup/rust.service" "$service"
}

restore() {
    [[ -f $backup/python.service && -f $backup/server.py ]]
    if ! cmp -s "$backup/server.py" "$old"; then
        [[ ! -e $old ]]
        install -m 0644 "$backup/server.py" "$old"
    fi
    install -m 0644 "$backup/python.service" "$service.previous"
    mv -fT "$service.previous" "$service"
    systemctl daemon-reload
    systemctl restart "$unit"
    systemctl is-active "$unit"
    echo "Python relay restored"
}

case "$1" in
apply)
    # Preserve the exact port, service account, restart policy and proxy configuration.
    [[ -f $old && ! -L $old && -x $bin && ! -L $bin && ! -e $backup ]]
    [[ $(systemctl show -p WorkingDirectory --value "$unit") == "$base" ]]
    [[ $(systemctl show -p FragmentPath --value "$unit") == "$service" ]]
    [[ -z $(systemctl show -p DropInPaths --value "$unit") ]]
    [[ $(grep -c '^ExecStart=' "$service") == 1 ]]
    grep -Eq '^ExecStart=.*server\.py([[:space:]]|$)' "$service"
    grep -q '^Environment=.*LINGKONG_RELAY_PORT=' "$service"
    systemctl is-active --quiet "$unit"
    [[ "$2" =~ ^[a-f0-9]{64}$ && $(sha256sum "$bin" | cut -d' ' -f1) == "$2" ]]
    # Pass the existing listener address explicitly when the old server hard-coded it.
    [[ "$3" =~ ^[0-9a-fA-F:.]+$ ]]
    install -d -m 0700 "$backup"
    cp -p "$service" "$backup/python.service"
    cp -p "$old" "$backup/server.py"
    install -m 0700 "$0" "$backup/migrate.sh"
    sed -e "s|^ExecStart=.*|Environment=LINGKONG_RELAY_HOST=$3\nExecStart=$bin|" \
        "$service" >"$backup/rust.service"
    systemd-analyze verify "$backup/rust.service" >/dev/null
    systemd-run --quiet --unit="$timer" --on-active=5min --timer-property=AccuracySec=1s \
        /bin/bash "$backup/migrate.sh" rollback
    systemctl is-active --quiet "$timer.timer"
    install -m 0644 "$backup/rust.service" "$service.next"
    mv -fT "$service.next" "$service"
    systemctl daemon-reload
    if ! systemctl restart "$unit" || ! check_new; then
        systemctl stop "$timer.timer" || true
        restore
        exit 1
    fi
    echo "Rust relay started. Rollback timer active until confirmed."
    ;;
rollback)
    systemctl stop "$timer.timer" 2>/dev/null || true
    restore
    ;;
confirm)
    check_new
    cmp -s "$backup/server.py" "$old"
    systemctl is-active --quiet "$timer.timer"
    systemctl stop "$timer.timer"
    if systemctl is-active --quiet "$timer.service"; then exit 1; fi
    check_new
    echo "Rust relay confirmed. Legacy files retained until cleanup."
    ;;
cleanup)
    check_new
    if systemctl is-active --quiet "$timer.timer" || systemctl is-active --quiet "$timer.service"; then exit 1; fi
    [[ -f $old && ! -L $old && ! -L $backup ]]
    cmp -s "$backup/server.py" "$old"
    rm -- "$old" "$backup/server.py" "$backup/python.service" "$backup/rust.service" "$backup/migrate.sh"
    rmdir -- "$backup"
    echo "Legacy service and temporary rollback copies removed."
    ;;
*) echo "usage: migrate.sh apply SHA256 CURRENT_BIND_ADDRESS | rollback | confirm | cleanup" >&2; exit 2 ;;
esac

