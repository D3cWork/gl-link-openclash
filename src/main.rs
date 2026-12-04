//! GL-Link's OpenClash router extension (docs/openclash.md): OpenClash's everyday controls
//! for the apps and the router's screen. It never installs or configures OpenClash; it
//! controls it where it's installed.
//!
//! - **The core** (Mihomo): its REST API on 127.0.0.1 (`openclash.config.cn_port`, 9090 by
//!   default, with `dashboard_password` as its secret), the only network it may reach.
//! - **Through gllinkd:** OpenClash's uci settings (`router.uci.*`), starting and stopping it
//!   (`router.service`), and its subscription update (`router.run`).
//!
//! Single-threaded but for two helpers: one reads gllinkd's messages, and slow work (starting,
//! updating subscriptions) runs on its own thread so the controls keep answering.

mod http;
mod power;

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use gllink_router_ext::{Command, Rpc};

const NAME: &str = "OpenClash";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const MODES: [(&str, &str); 3] = [("rule", "Rule"), ("global", "Global"), ("direct", "Direct")];
const DELAY_URL: &str = "https%3A%2F%2Fwww.gstatic.com%2Fgenerate_204";
const SUBSCRIPTION: &str = "/usr/share/openclash/openclash.sh";
/// The subscription GL-Link adds; OpenClash keeps its config as `<name>.yaml`.
const SUB_NAME: &str = "GL-Link";
/// Most nodes a group's choice lists (a provider's whole list can be thousands).
const MAX_OPTIONS: usize = 300;

/// OpenClash as last read.
#[derive(Default)]
struct Oc {
    installed: bool,
    port: u16,
    secret: String,
    /// Its core's API answers.
    running: bool,
    /// Set to run (uci `enable`), and whether procd runs it: with `running`, what the switch
    /// shows (`power::shown`).
    enabled: bool,
    service_up: Option<bool>,
    /// When procd was last asked: every minute while OpenClash is wholly off.
    asked_procd: Option<Instant>,
    version: Option<String>,
    mode: Option<String>,
    /// Selector groups: (name, nodes, the node it uses).
    groups: Vec<(String, Vec<String>, String)>,
    connections: Option<usize>,
    totals: Option<(u64, u64, Instant)>,
    rates: Option<(f64, f64)>,
    delay: Option<u64>,
    /// A turn on or off under way (`power::turn`, on its own thread).
    job: Arc<Mutex<Option<power::Job>>>,
    /// A slow job (a subscription update) under way.
    busy: Option<String>,
    /// The subscription GL-Link manages ("GL-Link"), else the first one: its uci section,
    /// name and address.
    subscription: Option<(String, String, String)>,
    declared: Vec<String>,
}

/// What a slow job says when it's done.
enum Done {
    Note(String),
}

fn main() {
    let (rpc, commands) = Rpc::start(NAME, VERSION);
    let (done_tx, done_rx) = mpsc::channel::<Done>();
    let mut oc = Oc::default();
    let turns = power_worker(&rpc, oc.job.clone(), done_tx.clone());
    let mut last_poll = Instant::now() - Duration::from_secs(3600);
    let mut last_delay = Instant::now() - Duration::from_secs(3600);
    loop {
        let every = if oc.job.lock().expect("job").is_some() {
            Duration::from_secs(2)
        } else if !oc.installed {
            Duration::from_secs(600)
        } else {
            Duration::from_secs(5)
        };
        if last_poll.elapsed() >= every {
            poll(&rpc, &mut oc);
            if oc.running && last_delay.elapsed() >= Duration::from_secs(600) {
                measure_delay(&mut oc);
                last_delay = Instant::now();
            }
            publish(&rpc, &mut oc);
            last_poll = Instant::now();
        }
        match wait(&commands, &done_rx, Duration::from_millis(500)) {
            Some(Event::Command(cmd)) => {
                handle(&rpc, &mut oc, cmd, &done_tx, &turns);
                publish(&rpc, &mut oc);
            }
            Some(Event::Done(Done::Note(text))) => {
                oc.busy = None;
                if !text.is_empty() {
                    rpc.notify("status", json!({"text": text}));
                }
                last_poll = Instant::now() - Duration::from_secs(3600);
            }
            None => {}
        }
    }
}

/// One thread turns OpenClash on and off, one turn at a time; the last asked for wins.
fn power_worker(
    rpc: &Arc<Rpc>,
    job: Arc<Mutex<Option<power::Job>>>,
    done: Sender<Done>,
) -> Sender<bool> {
    let (tx, rx) = mpsc::channel::<bool>();
    let rpc = rpc.clone();
    let pending = Arc::new(Mutex::new(Vec::<bool>::new()));
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut on = first;
            loop {
                // The last asked for wins.
                while let Ok(next) = rx.try_recv() {
                    on = next;
                }
                let j = job.clone();
                let phase = move |p: &str| {
                    *j.lock().expect("job") = Some(power::Job {
                        on,
                        phase: p.to_owned(),
                    });
                };
                let p = pending.clone();
                let r = &rx;
                let newer = move || {
                    let mut p = p.lock().expect("pending");
                    while let Ok(next) = r.try_recv() {
                        p.push(next);
                    }
                    !p.is_empty()
                };
                let note = power::turn(&rpc, on, &phase, &newer);
                let next = pending.lock().expect("pending").drain(..).next_back();
                match next {
                    Some(n) => on = n,
                    None => {
                        *job.lock().expect("job") = None;
                        let _ = done.send(Done::Note(note));
                        break;
                    }
                }
            }
        }
    });
    tx
}

enum Event {
    Command(Command),
    Done(Done),
}

fn wait(commands: &Receiver<Command>, done: &Receiver<Done>, within: Duration) -> Option<Event> {
    if let Ok(d) = done.try_recv() {
        return Some(Event::Done(d));
    }
    match commands.recv_timeout(within) {
        Ok(c) => Some(Event::Command(c)),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => std::process::exit(0),
    }
}

/// Reads OpenClash's settings (through gllinkd) and its core (directly).
fn poll(rpc: &Rpc, oc: &mut Oc) {
    let uci = rpc.request(
        "router.uci.show",
        json!({"config": "openclash"}),
        Duration::from_secs(15),
    );
    let Ok(Value::Object(uci)) = uci else {
        oc.installed = false;
        oc.running = false;
        return;
    };
    oc.installed = true;
    let get = |k: &str| {
        uci.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    oc.port = get("config.cn_port").parse().unwrap_or(9090);
    oc.enabled = get("config.enable") == "1";
    oc.subscription = subscription(&uci);
    oc.secret = get("config.dashboard_password");
    if oc.mode.is_none() {
        let m = get("config.proxy_mode");
        if !m.is_empty() {
            oc.mode = Some(m);
        }
    }
    let api = http::Api::new(oc.port, &oc.secret);
    match api.get("/version") {
        Ok(v) => {
            oc.running = true;
            oc.version = v["version"].as_str().map(str::to_owned);
        }
        Err(_) => {
            oc.running = false;
            oc.rates = None;
            oc.totals = None;
        }
    }
    if !oc.running {
        // procd, for what the core can't say: still starting, or still stopping. While
        // it's wholly off, once a minute (it could be started from LuCI).
        let busy =
            oc.enabled || oc.service_up == Some(true) || oc.job.lock().expect("job").is_some();
        if busy
            || oc
                .asked_procd
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            oc.service_up = power::service_up(rpc);
            oc.asked_procd = Some(Instant::now());
        }
        return;
    }
    oc.service_up = Some(true);
    if let Ok(c) = api.get("/configs") {
        oc.mode = c["mode"].as_str().map(str::to_lowercase);
    }
    if let Ok(p) = api.get("/proxies") {
        let mut groups = Vec::new();
        if let Some(map) = p["proxies"].as_object() {
            for (name, g) in map {
                if g["type"] == "Selector" && name != "GLOBAL" {
                    let nodes: Vec<String> = g["all"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|n| n.as_str().map(str::to_owned))
                        .take(MAX_OPTIONS)
                        .collect();
                    groups.push((
                        name.clone(),
                        nodes,
                        g["now"].as_str().unwrap_or_default().to_owned(),
                    ));
                }
            }
        }
        oc.groups = groups;
    }
    if let Ok(c) = api.get("/connections") {
        let up = c["uploadTotal"].as_u64().unwrap_or(0);
        let down = c["downloadTotal"].as_u64().unwrap_or(0);
        let now = Instant::now();
        if let Some((pu, pd, at)) = oc.totals {
            let secs = now.duration_since(at).as_secs_f64().max(0.5);
            oc.rates = Some((
                up.saturating_sub(pu) as f64 / secs,
                down.saturating_sub(pd) as f64 / secs,
            ));
        }
        oc.totals = Some((up, down, now));
        oc.connections = c["connections"].as_array().map(Vec::len);
    }
}

/// OpenClash's subscriptions are `config_subscribe` sections (`@config_subscribe[n]` in `uci
/// show`): GL-Link's own, else the first.
fn subscription(uci: &serde_json::Map<String, Value>) -> Option<(String, String, String)> {
    let mut found = Vec::new();
    for (k, v) in uci {
        if v == "config_subscribe" && !k.contains('.') {
            let get = |o: &str| {
                uci.get(&format!("{k}.{o}"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            found.push((k.clone(), get("name"), get("address")));
        }
    }
    let pick = found
        .iter()
        .find(|(_, n, _)| n == SUB_NAME)
        .or_else(|| found.first())?;
    Some(pick.clone())
}

/// A subscription URL shown without its token: "https://sub.example.com/…".
fn masked(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or(host);
    if scheme.is_empty() {
        host.to_owned()
    } else {
        format!("{scheme}://{host}/…")
    }
}

/// Adds or updates GL-Link's subscription, downloads it and switches OpenClash to it; an empty
/// URL removes it. Runs on its own thread: a download takes a while.
fn set_subscription(
    rpc: &Rpc,
    url: &str,
    existing: Option<(String, String)>,
    running: bool,
) -> String {
    let t = Duration::from_secs(15);
    let ours = existing.filter(|(s, _)| !s.is_empty());
    if url.is_empty() {
        return match ours {
            Some((section, _)) => match rpc.request(
                "router.uci.delete",
                json!({"config":"openclash","section": section}),
                t,
            ) {
                Ok(_) => "Subscription removed.".into(),
                Err(e) => format!("The subscription couldn't be removed: {e}"),
            },
            None => "No subscription to remove.".into(),
        };
    }
    let section = match ours {
        Some((s, _)) => s,
        None => match rpc.request(
            "router.uci.add",
            json!({"config":"openclash","type":"config_subscribe"}),
            t,
        ) {
            Ok(Value::String(s)) => s,
            Ok(_) | Err(_) => return "The subscription couldn't be added.".into(),
        },
    };
    for (option, value) in [("name", SUB_NAME), ("address", url), ("enabled", "1")] {
        if let Err(e) = rpc.request(
            "router.uci.set",
            json!({"config":"openclash","section": section,"option": option,"value": value}),
            t,
        ) {
            return format!("The subscription couldn't be saved: {e}");
        }
    }
    match rpc.request(
        "router.run",
        json!({"path": SUBSCRIPTION}),
        Duration::from_secs(620),
    ) {
        Ok(v) if v["code"] == 0 => {}
        Ok(v) => {
            return format!(
                "The subscription was saved, but downloading it failed (exit {}). Check the URL.",
                v["code"]
            )
        }
        Err(e) => return format!("The subscription was saved, but downloading it failed: {e}"),
    }
    let path = format!("/etc/openclash/config/{SUB_NAME}.yaml");
    let _ = rpc.request(
        "router.uci.set",
        json!({"config":"openclash","section":"config","option":"config_path","value": path}),
        t,
    );
    if running {
        let _ = rpc.request(
            "router.service",
            json!({"name":"openclash","action":"restart"}),
            Duration::from_secs(130),
        );
        "Subscription ready; OpenClash restarted with it.".into()
    } else {
        "Subscription ready. Turn OpenClash on to use it.".into()
    }
}

/// The main group's node's delay (ms), as the core measures it.
fn measure_delay(oc: &mut Oc) {
    let Some((_, _, now)) = oc.groups.first() else {
        return;
    };
    let api = http::Api::new(oc.port, &oc.secret);
    let path = format!(
        "/proxies/{}/delay?timeout=3000&url={DELAY_URL}",
        http::encode(now)
    );
    oc.delay = api.get(&path).ok().and_then(|v| v["delay"].as_u64());
}

fn mode_title(m: &str) -> &'static str {
    MODES
        .iter()
        .find(|(k, _)| *k == m)
        .map_or("Rule", |(_, t)| t)
}

/// Declares what changed shape, then every value.
fn publish(rpc: &Rpc, oc: &mut Oc) {
    let mut want: Vec<Value> = Vec::new();
    if oc.installed {
        want.push(
            json!({"id":"running","kind":"switch","name":"OpenClash","symbol":"paperplane.fill",
            "confirm":"Devices stop going through OpenClash."}),
        );
        want.push(
            json!({"id":"subscription","kind":"text","name":"Subscription URL","symbol":"link",
            "secret": true, "placeholder": "https://…",
            "confirm": "OpenClash downloads it and switches to it."}),
        );
        want.push(
            json!({"id":"mode","kind":"choice","name":"Mode","symbol":"arrow.triangle.branch",
            "options": MODES.iter().map(|(_, t)| *t).collect::<Vec<_>>()}),
        );
        for (name, nodes, _) in &oc.groups {
            want.push(
                json!({"id": format!("group/{name}"), "kind":"choice", "name": name,
                "symbol":"globe", "options": nodes}),
            );
        }
        want.push(json!({"id":"down","kind":"reading","name":"Download","unit":"B/s","history":true,"symbol":"arrow.down"}));
        want.push(json!({"id":"up","kind":"reading","name":"Upload","unit":"B/s","history":true,"symbol":"arrow.up"}));
        want.push(
            json!({"id":"connections","kind":"reading","name":"Connections","symbol":"link"}),
        );
        want.push(
            json!({"id":"delay","kind":"reading","name":"Delay","unit":"ms","symbol":"timer"}),
        );
        want.push(json!({"id":"core","kind":"reading","name":"Core","symbol":"cpu"}));
        want.push(json!({"id":"update_subscription","kind":"button","name":"Update Subscriptions",
            "symbol":"arrow.clockwise","confirm":"Fetches every subscription again; OpenClash restarts if they changed."}));
        want.push(
            json!({"id":"flush_dns","kind":"button","name":"Flush DNS","symbol":"trash",
            "confirm":"Clears OpenClash's DNS and fake-IP caches."}),
        );
        want.push(
            json!({"id":"test_delays","kind":"button","name":"Test Delays","symbol":"timer"}),
        );
    }
    let ids: Vec<String> = want
        .iter()
        .map(|e| e["id"].as_str().unwrap_or_default().to_owned())
        .collect();
    if ids != oc.declared {
        let gone: Vec<&String> = oc.declared.iter().filter(|d| !ids.contains(d)).collect();
        if !gone.is_empty() {
            rpc.notify("entities.remove", json!(gone));
        }
        rpc.notify("entities.declare", Value::Array(want));
        let mut card = vec!["running".to_owned(), "mode".to_owned()];
        if let Some((g, _, _)) = oc.groups.first() {
            card.push(format!("group/{g}"));
        }
        card.extend(["down".to_owned(), "up".to_owned()]);
        if oc.installed {
            rpc.notify("cards.declare", json!([{"id":"main","title":"OpenClash","symbol":"paperplane.fill","entities":card}]));
        }
        oc.declared = ids;
    }
    if !oc.installed {
        rpc.notify(
            "status",
            json!({"text": "OpenClash isn't installed on this router."}),
        );
        return;
    }
    let mut state = BTreeMap::new();
    let job = oc.job.lock().expect("job").clone();
    let (shown_on, power_text) = power::shown(
        job.as_ref(),
        power::Look {
            enabled: oc.enabled,
            core_up: oc.running,
            service_up: oc.service_up,
        },
    );
    state.insert("running".to_owned(), json!(shown_on));
    state.insert(
        "subscription".to_owned(),
        oc.subscription
            .as_ref()
            .filter(|(_, _, a)| !a.is_empty())
            .map_or(Value::Null, |(_, _, a)| json!(masked(a))),
    );
    state.insert(
        "mode".to_owned(),
        json!(mode_title(oc.mode.as_deref().unwrap_or("rule"))),
    );
    for (name, _, now) in &oc.groups {
        state.insert(format!("group/{name}"), json!(now));
    }
    let (up, down) = oc.rates.map_or((Value::Null, Value::Null), |(u, d)| {
        (json!(u.round()), json!(d.round()))
    });
    state.insert("down".to_owned(), down);
    state.insert("up".to_owned(), up);
    state.insert("connections".to_owned(), json!(oc.connections));
    state.insert("delay".to_owned(), json!(oc.delay));
    state.insert("core".to_owned(), json!(oc.version));
    rpc.notify("state", json!(state));
    let live: BTreeMap<String, bool> = [
        "mode",
        "down",
        "up",
        "connections",
        "delay",
        "flush_dns",
        "test_delays",
    ]
    .iter()
    .map(|k| ((*k).to_owned(), oc.running))
    .chain(
        oc.groups
            .iter()
            .map(|(g, _, _)| (format!("group/{g}"), oc.running)),
    )
    .collect();
    rpc.notify("available", json!(live));
    let text = if job.is_some() {
        power_text
    } else if let Some(b) = &oc.busy {
        b.clone()
    } else if oc.running && oc.enabled {
        let node = oc
            .groups
            .first()
            .map(|(_, _, n)| n.as_str())
            .unwrap_or_default();
        format!(
            "Running · {}{}",
            mode_title(oc.mode.as_deref().unwrap_or("rule")),
            if node.is_empty() {
                String::new()
            } else {
                format!(" · {node}")
            }
        )
    } else {
        power_text
    };
    rpc.notify("status", json!({"text": text}));
}

/// A control set or pressed from an app or the screen. Answered at once (gllinkd waits 10 s
/// at most); what takes longer reports through the status line.
fn handle(rpc: &Arc<Rpc>, oc: &mut Oc, cmd: Command, done: &Sender<Done>, turns: &Sender<bool>) {
    let api = http::Api::new(oc.port, &oc.secret);
    let result: Result<(), String> = match (cmd.method.as_str(), cmd.entity.as_str()) {
        ("entity.set", "running") => {
            let on = cmd.value.as_bool().unwrap_or(false);
            // Shown at once; the worker says how it goes (`power::turn`).
            *oc.job.lock().expect("job") = Some(power::Job {
                on,
                phase: if on { "Starting…" } else { "Stopping…" }.to_owned(),
            });
            turns
                .send(on)
                .map_err(|_| "OpenClash can't be turned on or off now.".to_owned())
        }
        ("entity.set", "mode") => {
            let title = cmd.value.as_str().unwrap_or_default();
            match MODES.iter().find(|(_, t)| *t == title) {
                Some((key, _)) => api
                    .send("PATCH", "/configs", &json!({"mode": key}))
                    .map(|_| {
                        oc.mode = Some((*key).to_owned());
                        // Lasts a restart: OpenClash writes its config from uci.
                        let _ = rpc.request("router.uci.set",
                            json!({"config":"openclash","section":"config","option":"proxy_mode","value": key}),
                            Duration::from_secs(15));
                    }),
                None => Err("Not a mode.".into()),
            }
        }
        ("entity.set", e) if e.starts_with("group/") => {
            let group = &e["group/".len()..];
            let node = cmd.value.as_str().unwrap_or_default();
            api.send(
                "PUT",
                &format!("/proxies/{}", http::encode(group)),
                &json!({"name": node}),
            )
            .map(|_| {
                if let Some(g) = oc.groups.iter_mut().find(|(n, _, _)| n == group) {
                    g.2 = node.to_owned();
                }
                oc.delay = None;
            })
        }
        ("entity.set", "subscription") => {
            let url = cmd.value.as_str().unwrap_or_default().trim().to_owned();
            if !(url.is_empty() || url.starts_with("https://") || url.starts_with("http://")) {
                Err("A subscription URL starts with https://.".into())
            } else if oc.busy.is_some() {
                Err("Busy with the subscription already.".into())
            } else {
                oc.busy = Some(
                    if url.is_empty() {
                        "Removing the subscription…"
                    } else {
                        "Downloading the subscription…"
                    }
                    .into(),
                );
                let r = rpc.clone();
                let d = done.clone();
                // Only GL-Link's own is changed: one added in LuCI stays as it is.
                let existing = oc
                    .subscription
                    .clone()
                    .filter(|(_, n, _)| n == SUB_NAME)
                    .map(|(sec, _, a)| (sec, a));
                let running = oc.running;
                std::thread::spawn(move || {
                    let note = set_subscription(&r, &url, existing, running);
                    let _ = d.send(Done::Note(note));
                });
                Ok(())
            }
        }
        ("entity.press", "flush_dns") => api
            .send("POST", "/cache/fakeip/flush", &Value::Null)
            .and_then(|_| api.send("POST", "/cache/dns/flush", &Value::Null))
            .map(|_| ()),
        ("entity.press", "test_delays") => {
            measure_delay(oc);
            Ok(())
        }
        ("entity.press", "update_subscription") => {
            if oc.busy.is_some() {
                Err("Already updating.".into())
            } else {
                oc.busy = Some("Updating subscriptions…".into());
                let r = rpc.clone();
                let d = done.clone();
                std::thread::spawn(move || {
                    let out = r.request(
                        "router.run",
                        json!({"path": SUBSCRIPTION}),
                        Duration::from_secs(620),
                    );
                    let note = match out {
                        Ok(v) if v["code"] == 0 => "Subscriptions updated.".to_owned(),
                        Ok(v) => format!("Updating subscriptions failed (exit {}).", v["code"]),
                        Err(e) => format!("Updating subscriptions failed: {e}"),
                    };
                    let _ = d.send(Done::Note(note));
                });
                Ok(())
            }
        }
        _ => Err("Not one of its controls.".into()),
    };
    rpc.answer(cmd.id, result);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscriptions() {
        let uci: serde_json::Map<String, Value> = serde_json::from_value(json!({
            "config": "openclash", "config.enable": "0",
            "@config_subscribe[0]": "config_subscribe", "@config_subscribe[0].name": "Old",
            "@config_subscribe[0].address": "https://a.example/sub?token=x",
            "@config_subscribe[1]": "config_subscribe", "@config_subscribe[1].name": "GL-Link",
            "@config_subscribe[1].address": "https://user:pw@b.example:8443/api/v1/client?token=secret"
        })).unwrap();
        let (section, name, address) = subscription(&uci).unwrap();
        assert_eq!(section, "@config_subscribe[1]");
        assert_eq!(name, "GL-Link");
        assert_eq!(masked(&address), "https://b.example:8443/…");
        assert!(subscription(&serde_json::Map::new()).is_none());
    }
}
