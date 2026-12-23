//! OpenClash's basic settings in GL-Link, and the way to all of them in LuCI.
//!
//! Each is one of OpenClash's own uci options, with only the values its LuCI page offers
//! (`luci/model/cbi/openclash/settings.lua`, 0.48), read back from uci every poll. OpenClash
//! reads them when it starts, so a change restarts it while it's on (through the same worker
//! as on and off, run to its end and followed until it's back). What isn't here is in LuCI.

use crate::t;
use gllink_router_ext::{json, Value};

/// The section the apps show them under.
pub const SECTION: &str = "Settings";
/// OpenClash's page in LuCI.
pub const LUCI_PATH: &str = "/cgi-bin/luci/admin/services/openclash";

/// `en_mode`: (value, title). `operation_mode` is set to its family with it, as LuCI does.
const OPERATION_MODES: [(&str, &str); 6] = [
    ("fake-ip", "Fake-IP"),
    ("fake-ip-tun", "Fake-IP (TUN)"),
    ("fake-ip-mix", "Fake-IP (Mix)"),
    ("redir-host", "Redir-Host"),
    ("redir-host-tun", "Redir-Host (TUN)"),
    ("redir-host-mix", "Redir-Host (Mix)"),
];
/// `enable_redirect_dns`.
const DNS_MODES: [(&str, &str); 3] = [("1", "Dnsmasq"), ("2", "Firewall"), ("0", "Off")];
/// The hour of the daily subscription update.
const UPDATE_HOUR: &str = "4";

/// A setting: its entity id, and how it reads and writes OpenClash's uci.
pub struct Setting {
    pub id: &'static str,
    kind: Kind,
}

enum Kind {
    /// A uci flag, "1" or "0".
    Flag(&'static str),
    Choice {
        option: &'static str,
        values: &'static [(&'static str, &'static str)],
    },
    /// The daily subscription update: several options at once.
    DailyUpdate,
}

pub const ALL: [Setting; 7] = [
    Setting {
        id: "set/en_mode",
        kind: Kind::Choice {
            option: "en_mode",
            values: &OPERATION_MODES,
        },
    },
    Setting {
        id: "set/redirect_dns",
        kind: Kind::Choice {
            option: "enable_redirect_dns",
            values: &DNS_MODES,
        },
    },
    Setting {
        id: "set/router_self_proxy",
        kind: Kind::Flag("router_self_proxy"),
    },
    Setting {
        id: "set/udp",
        kind: Kind::Flag("enable_udp_proxy"),
    },
    Setting {
        id: "set/quic",
        kind: Kind::Flag("disable_udp_quic"),
    },
    Setting {
        id: "set/ipv6",
        kind: Kind::Flag("ipv6_enable"),
    },
    Setting {
        id: "set/daily_update",
        kind: Kind::DailyUpdate,
    },
];

/// Start at boot: the init script's `enable` / `disable`, not uci.
pub const BOOT: &str = "set/boot";

pub fn find(id: &str) -> Option<&'static Setting> {
    ALL.iter().find(|s| s.id == id)
}

/// The entities: Start at Boot, then each setting, under "Settings"; and LuCI's link, when
/// gllinkd says where LuCI is (`router.luci`; `http` preferred, as GL firmware serves it).
pub fn entities(luci: &Value) -> Vec<Value> {
    let restart = "Restarts OpenClash if it's on.";
    let mut v = Vec::new();
    if let Some((scheme, port)) = luci_address(luci) {
        v.push(
            json!({"id": "luci", "kind": "link", "name": "OpenClash in LuCI",
            "symbol": "safari", "scheme": scheme, "port": port, "path": LUCI_PATH,
            "detail": "Every OpenClash setting. Sign in with the router's admin password."}),
        );
    }
    v.push(
        json!({"id": BOOT, "kind": "switch", "name": "Start at Boot", "symbol": "power",
        "section": SECTION,
        "detail": "Off: OpenClash stays off after the router restarts, even if it was on."}),
    );
    v.push(json!({"id": "set/en_mode", "kind": "choice", "name": "Operation Mode",
        "symbol": "arrow.triangle.swap", "section": SECTION,
        "options": OPERATION_MODES.iter().map(|(_, t)| *t).collect::<Vec<_>>(),
        "detail": t("%@ %@", [t("How devices' traffic reaches OpenClash. TUN needs kmod-tun.", []), t(restart, [])])}));
    v.push(json!({"id": "set/redirect_dns", "kind": "choice", "name": "DNS Hijack",
        "symbol": "network", "section": SECTION,
        "options": DNS_MODES.iter().map(|(_, t)| *t).collect::<Vec<_>>(),
        "detail": t("%@ %@", [t("How the router's lookups go through OpenClash. Off breaks Fake-IP.", []), t(restart, [])])}));
    for (id, name, symbol, detail) in [
        (
            "set/router_self_proxy",
            "Proxy the Router Itself",
            "wifi.router",
            "The router's own traffic (updates, Tailscale's control) goes through OpenClash too.",
        ),
        (
            "set/udp",
            "Proxy UDP",
            "arrow.up.arrow.down",
            "Games and calls go through OpenClash too.",
        ),
        (
            "set/quic",
            "Block QUIC",
            "hand.raised",
            "Sites fall back to TCP, which OpenClash proxies better.",
        ),
        (
            "set/ipv6",
            "Proxy IPv6",
            "6.circle",
            "Off: IPv6 traffic bypasses OpenClash.",
        ),
    ] {
        v.push(
            json!({"id": id, "kind": "switch", "name": name, "symbol": symbol,
            "section": SECTION, "detail": t("%@ %@", [t(detail, []), t(restart, [])])}),
        );
    }
    v.push(
        json!({"id": "set/daily_update", "kind": "switch", "name": "Update Subscription Daily",
        "symbol": "calendar", "section": SECTION,
        "detail": t("%@ %@", [t("At %@:00, while OpenClash is on.", [json!(UPDATE_HOUR)]), t(restart, [])])}),
    );
    v
}

/// LuCI's address from `router.luci`: ("http", 8080), else https.
pub fn luci_address(luci: &Value) -> Option<(&'static str, u64)> {
    let port = |k: &str| luci[k].as_u64().filter(|p| *p > 0 && *p < 65536);
    port("http")
        .map(|p| ("http", p))
        .or_else(|| port("https").map(|p| ("https", p)))
}

/// Each setting's value as the apps show it, from `uci show openclash`.
pub fn values(uci: &serde_json::Map<String, Value>) -> Vec<(&'static str, Value)> {
    let get = |o: &str| {
        uci.get(&format!("config.{o}"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    ALL.iter()
        .map(|s| {
            let v = match &s.kind {
                Kind::Flag(o) => json!(get(o) == "1"),
                Kind::Choice { option, values } => {
                    let now = get(option);
                    values
                        .iter()
                        .find(|(k, _)| *k == now)
                        .map_or(Value::Null, |(_, t)| json!(t))
                }
                Kind::DailyUpdate => json!(
                    get("auto_update") == "1"
                        && get("config_auto_update_mode") != "1"
                        && get("config_update_week_time") == "*"
                ),
            };
            (s.id, v)
        })
        .collect()
}

/// The uci writes a new value makes, as (option, value); Err for a value that isn't one.
pub fn writes(s: &Setting, value: &Value) -> Result<Vec<(&'static str, String)>, String> {
    match &s.kind {
        Kind::Flag(o) => {
            let on = value.as_bool().ok_or("On or off.")?;
            Ok(vec![(o, if on { "1" } else { "0" }.to_owned())])
        }
        Kind::Choice { option, values } => {
            let title = value.as_str().unwrap_or_default();
            let (key, _) = values
                .iter()
                .find(|(_, t)| *t == title)
                .ok_or("Not one of its options.")?;
            let mut w = vec![(*option, (*key).to_owned())];
            if *option == "en_mode" {
                let family = if key.starts_with("fake-ip") {
                    "fake-ip"
                } else {
                    "redir-host"
                };
                w.push(("operation_mode", family.to_owned()));
            }
            Ok(w)
        }
        Kind::DailyUpdate => {
            let on = value.as_bool().ok_or("On or off.")?;
            Ok(if on {
                vec![
                    ("auto_update", "1".into()),
                    ("config_auto_update_mode", "0".into()),
                    ("config_update_week_time", "*".into()),
                    ("auto_update_time", UPDATE_HOUR.into()),
                ]
            } else {
                vec![("auto_update", "0".into())]
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Mudi 7's settings on Dec 4 2026.
    fn mudi() -> serde_json::Map<String, Value> {
        serde_json::from_value(json!({
            "config.en_mode": "fake-ip", "config.operation_mode": "fake-ip",
            "config.enable_redirect_dns": "1", "config.router_self_proxy": "1",
            "config.enable_udp_proxy": "1", "config.disable_udp_quic": "1",
            "config.ipv6_enable": "0", "config.auto_update": "0"
        }))
        .unwrap()
    }

    #[test]
    fn reads_openclashs_values() {
        let v: std::collections::BTreeMap<_, _> = values(&mudi()).into_iter().collect();
        assert_eq!(v["set/en_mode"], json!("Fake-IP"));
        assert_eq!(v["set/redirect_dns"], json!("Dnsmasq"));
        assert_eq!(v["set/router_self_proxy"], json!(true));
        assert_eq!(v["set/ipv6"], json!(false));
        assert_eq!(v["set/daily_update"], json!(false));
        // A value LuCI wouldn't set reads as none, not as a guess.
        let mut odd = mudi();
        odd.insert("config.en_mode".into(), json!("something-new"));
        let v: std::collections::BTreeMap<_, _> = values(&odd).into_iter().collect();
        assert!(v["set/en_mode"].is_null());
    }

    #[test]
    fn writes_only_openclashs_own_values() {
        let w = writes(find("set/en_mode").unwrap(), &json!("Redir-Host (TUN)")).unwrap();
        assert_eq!(
            w,
            [
                ("en_mode", "redir-host-tun".to_owned()),
                ("operation_mode", "redir-host".to_owned())
            ]
        );
        assert!(writes(find("set/en_mode").unwrap(), &json!("tproxy")).is_err());
        assert_eq!(
            writes(find("set/redirect_dns").unwrap(), &json!("Off")).unwrap(),
            [("enable_redirect_dns", "0".to_owned())]
        );
        assert_eq!(
            writes(find("set/quic").unwrap(), &json!(false)).unwrap(),
            [("disable_udp_quic", "0".to_owned())]
        );
        assert!(writes(find("set/quic").unwrap(), &json!("yes")).is_err());
        let daily = writes(find("set/daily_update").unwrap(), &json!(true)).unwrap();
        assert!(daily.contains(&("config_update_week_time", "*".to_owned())));
        // Read back as on.
        let mut uci = mudi();
        for (o, v) in daily {
            uci.insert(format!("config.{o}"), json!(v));
        }
        let v: std::collections::BTreeMap<_, _> = values(&uci).into_iter().collect();
        assert_eq!(v["set/daily_update"], json!(true));
    }

    #[test]
    fn luci_where_gllinkd_says() {
        assert_eq!(
            luci_address(&json!({"http": 8080, "https": 8443})),
            Some(("http", 8080))
        );
        assert_eq!(
            luci_address(&json!({"http": null, "https": 8443})),
            Some(("https", 8443))
        );
        assert_eq!(luci_address(&Value::Null), None);
        let e = entities(&json!({"http": 8080}));
        assert_eq!(e[0]["kind"], "link");
        assert_eq!(e[0]["path"], LUCI_PATH);
        assert!(e[1..].iter().all(|x| x["section"] == SECTION));
        assert!(entities(&Value::Null).iter().all(|x| x["kind"] != "link"));
    }
}
