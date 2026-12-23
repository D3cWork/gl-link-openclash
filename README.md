# OpenClash for GL-Link

A [GL-Link](https://github.com/D3cWork/gl-link-extensions) router extension: OpenClash's
everyday controls in the GL-Link apps and on the router's own screen. GL-Link carries it; add
it from a router's **Extensions** in the app.

It controls OpenClash where it's installed. **It never installs, updates or removes
OpenClash:** OpenClash takes over the router's DNS and firewall, and that's the owner's call, in
LuCI.

## What it does

| Entity | Kind | What | Through |
|---|---|---|---|
| `running` | switch | On or off, truthfully: On while OpenClash is set to run (so it starts at boot), its core answers, or procd runs it; Off only when none is. Off asks first, then sets `enable` 0, runs OpenClash's stop to its end and checks the core and its service are gone, stopping again if a start got in first. The last tap wins. See `src/power.rs` | uci `openclash.config.enable`, the init script, procd (`router.service` `status`) |
| `subscription` | text (secret) | The subscription URL. Setting it adds or updates the subscription named "GL-Link", downloads it and switches OpenClash to it (restarting OpenClash if it's running); clearing it removes it. One added in LuCI is never changed. Only its host is ever shown | uci `config_subscribe` (`router.uci.add`/`set`/`delete`), OpenClash's `openclash.sh`, `config_path` |
| `mode` | choice | Rule, Global, Direct | the core's `PATCH /configs`, and uci so it lasts a restart |
| `group/<name>` | choice | Each selector group's node | `GET /proxies`, `PUT /proxies/{group}` |
| `down`, `up` | reading, history | Throughput, bytes per second | the core's `/connections` totals, every 5 s |
| `connections`, `delay`, `core` | reading | Open connections; the main group's node's delay; the core's version | the core's API |
| `update_subscription`, `flush_dns`, `test_delays` | button | As LuCI's buttons | `openclash.sh`; `/cache/*/flush`; `/group/{name}/delay` |

| `luci` | link | OpenClash's page in LuCI (`/cgi-bin/luci/admin/services/openclash`), for everything not here; the apps open it at the address they reach the router by, on LuCI's port from gllinkd (`router.luci`) | — |
| `set/boot` | switch, Settings | Start at Boot: off, OpenClash stays off after a restart even if it was on | `router.service` `enable` / `disable`, `status`'s `boot` |
| `set/en_mode` | choice, Settings | Operation Mode: Fake-IP, Redir-Host, each also TUN or Mix (sets `operation_mode` with it, as LuCI does) | uci `en_mode`, `operation_mode` |
| `set/redirect_dns` | choice, Settings | DNS Hijack: Dnsmasq, Firewall, Off | uci `enable_redirect_dns` |
| `set/router_self_proxy`, `set/udp`, `set/quic`, `set/ipv6` | switch, Settings | Proxy the Router Itself, Proxy UDP, Block QUIC, Proxy IPv6 | uci `router_self_proxy`, `enable_udp_proxy`, `disable_udp_quic`, `ipv6_enable` |
| `set/daily_update` | switch, Settings | Update Subscription Daily, at 4:00 while it's on | uci `auto_update`, `config_auto_update_mode` 0, `config_update_week_time` `*`, `auto_update_time` 4 |

**Settings** (`src/settings.rs`) take only the values OpenClash's LuCI page offers and are
read back from uci at every poll. OpenClash reads them when it starts, so changing one while
it's on restarts it, through the same worker as on and off. The router's screen leaves them
out.

**The card:** running, mode, the main group's node, and throughput.
**Not installed:** it says so, declares nothing, and looks again every 10 minutes.

## Permissions

```json
"loopback": [9090],
"uci": ["openclash"],
"services": ["openclash"],
"run": ["/usr/share/openclash/openclash.sh"]
```

The core's REST API on 127.0.0.1:9090 (its secret is OpenClash's `dashboard_password`, read
through uci), OpenClash's settings, starting and stopping it, and its subscription script.
Nothing else: gllinkd runs it as a user of its own, with no other network.

## Building

```sh
cargo test
scripts/bundle.sh     # dist/app.gllink.openclash.tar.gz and its .sha256, both router CPUs
```

`scripts/bundle.sh` needs `cargo-zigbuild` and `zig`. The protocol is
[`gllink-router-ext`](https://github.com/D3cWork/gl-link-extensions/tree/main/router);
the guide is [`docs/router-extensions.md`](https://github.com/D3cWork/gl-link-extensions/blob/main/docs/router-extensions.md).

**Releasing:** set the version in `manifest.json` and `Cargo.toml`, tag `vX.Y.Z`; the release
workflow builds and attaches the bundle. GL-Link pins a release by version and SHA-256.

## Checked

- **Tests:** the core's HTTP answers (plain and chunked), names as path segments, which
  subscription is GL-Link's and how its URL is shown.
- **GL-Link's screen lab** (an OpenWrt VM; `lab/` is the stand-in OpenClash: its uci config,
  init script, subscription script, and a fake core): installed through gllinkd's API; on, then
  Running; Rule → Global (and to uci); a group's node; Flush DNS; Update Subscriptions; the
  subscription URL added, changed and removed (uci follows; only the host shown); off; values
  that aren't an option refused. The same from the router's screen.
- **On a Mudi 7** (GL fw 4.10.3) with OpenClash 0.48.002 installed, off: it runs as
  `glx-openclash` (uid 7100), 0.5 MB resident; gllinkd's API, GL's web UI and the internet
  are refused to it, port 9090 isn't; it reads OpenClash's uci through gllinkd.

- **The real OpenClash** (0.48.002, Mihomo v1.19.34, fake-ip, DNS redirect, the router's own
  traffic proxied: the Mudi 7's settings) in the lab VM, through gllinkd's API as the app
  sends it: Off from running leaves `enable` 0, no core or service, no OpenClash rules,
  dnsmasq restored, real answers to lookups; On reports "setting up DNS and the firewall"
  then Running; Off a second after On (the stop waits for OpenClash's setup, then undoes it)
  and On/Off/On/Off back to back both end wholly off.

- **Settings and the link**, in the lab VM against the real OpenClash: every setting reads
  what uci holds. Operation Mode → Redir-Host while running restarted it ("Restarting to
  apply the change…", then Running), with `en_mode` and `operation_mode` both written. Start at
  Boot added and removed `/etc/rc.d/S99openclash`. A change while off was saved and left it off.
  A value that isn't an option was refused by gllinkd. The link's path, signed in, is
  OpenClash's page in LuCI.

**Why 1.2.0 (Dec 2026).** On the Mudi 7, OpenClash ran with its DNS and firewall takeover
while the app said Off, and only SSH could stop it. gllinkd passed an extension only the last
4 KB of `uci show openclash` (13.5 KB there), so this extension never had `enable` or the
core's secret; the core refused it (401), and it took OpenClash for stopped, always. On
showed "Starting…" for two minutes, then Off, while OpenClash came up and stayed set to start
at every boot. Fixed in gllinkd (the whole output; service scripts run to their end, never
killed), and here (the switch from all three of `enable`, the core and procd; Off verified).
It needs a gllinkd with those fixes.

**1.3.0: languages (Dec 2026).** Its names, details, choices and status line follow the
app's language: English, Simplified and Traditional Chinese, Japanese, Spanish and French,
from `locales/<lang>.json` (English text to translation). The status line is sent as
`{"key", "args"}`, so "Running · Rule · <node>" is worded whole; a node's name stays as the
subscription has it. Host API 2: it needs gllinkd 0.59.0 or later, which an older one refuses.

MIT licence.
