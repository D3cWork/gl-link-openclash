#!/bin/sh
# Stand-in for OpenClash's subscription update in the screen lab: as the real one, each
# enabled subscription's config goes to /etc/openclash/config/<name>.yaml, and the first one
# becomes OpenClash's config when none is chosen. Nothing is downloaded.
. /lib/functions.sh
mkdir -p /etc/openclash/config
one() {
    config_get_bool enabled "$1" enabled 1
    config_get name "$1" name config
    config_get address "$1" address ""
    [ "$enabled" = 1 ] && [ -n "$address" ] || return 0
    logger -t openclash "lab: subscription $name from $address"
    sleep 2
    printf '# lab stand-in for %s\nproxies: []\n' "$name" > "/etc/openclash/config/$name.yaml"
    [ -n "$(uci -q get openclash.config.config_path)" ] || {
        uci set openclash.config.config_path="/etc/openclash/config/$name.yaml"; uci commit openclash; }
}
config_load openclash
config_foreach one config_subscribe
