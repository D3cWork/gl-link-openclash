# OpenClash for GL-Link

A [GL-Link](https://github.com/DecKirin/gl-link-extensions) router extension: OpenClash's
everyday controls in the GL-Link apps and on the router's own screen. GL-Link carries it; add
it from a router's **Extensions** in the app.

It controls OpenClash where it's installed. **It never installs, updates or removes
OpenClash:** OpenClash takes over the router's DNS and firewall, and that's the owner's call, in
LuCI.

## What it does

| Entity | Kind | What | Through |
|---|---|---|---|
| `running` | switch | On or off; "Starting…" / "Stopping…" until the core answers or is gone. Off asks first | uci `openclash.config.enable`, then the init script |
| `subscription` | text (secret) | The subscription URL. Setting it adds or updates the subscription named "GL-Link", downloads it and switches OpenClash to it (restarting OpenClash if it's running); clearing it removes it. One added in LuCI is never changed. Only its host is ever shown | uci `config_subscribe` (`router.uci.add`/`set`/`delete`), OpenClash's `openclash.sh`, `config_path` |
| `mode` | choice | Rule, Global, Direct | the core's `PATCH /configs`, and uci so it lasts a restart |
| `group/<name>` | choice | Each selector group's node | `GET /proxies`, `PUT /proxies/{group}` |
| `down`, `up` | reading, history | Throughput, bytes per second | the core's `/connections` totals, every 5 s |
| `connections`, `delay`, `core` | reading | Open connections; the main group's node's delay; the core's version | the core's API |
| `update_subscription`, `flush_dns`, `test_delays` | button | As LuCI's buttons | `openclash.sh`; `/cache/*/flush`; `/group/{name}/delay` |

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
[`gllink-router-ext`](https://github.com/DecKirin/gl-link-extensions/tree/router-sdk/router);
the guide is [`docs/router-extensions.md`](https://github.com/DecKirin/gl-link-extensions/blob/router-sdk/docs/router-extensions.md).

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

**Not yet:** OpenClash running for real (it needs a subscription first) and Mihomo's real
answers.

MIT licence.
