//! Turning OpenClash on and off, and saying truthfully which it is.
//!
//! OpenClash is three things, and "off" has to mean all three:
//!
//! - **Set to run**: uci `openclash.config.enable`. Its init script starts nothing while it's
//!   `0`, at boot or ever; while it's `1`, the router starts OpenClash at every boot.
//! - **Its service**: procd's `openclash` instance, the core. Asked of procd through gllinkd
//!   (`router.service` `status`), not through the init script, whose lock a start holds for
//!   minutes.
//! - **Its takeover of the router**: dnsmasq sending every lookup to the core, and firewall
//!   rules sending traffic to it. OpenClash's start adds them from a process it leaves behind,
//!   once the core answers (up to minutes after the start script ends); its stop removes them.
//!   They can't be read from here, so the stop is run to its end and the core checked gone.
//!
//! Off: `enable` 0 first (so a start still waiting for the init lock does nothing), then the
//! stop, run to its end (gllinkd never kills it: a stop killed half-way leaves dnsmasq sending
//! lookups to a core that's gone), then checked: no core, no service. A start that got the
//! lock first is stopped again. The switch shows On while any of the three is.

use std::time::{Duration, Instant};

use gllink_router_ext::{json, Rpc, Value};

use crate::http;

/// How long a stop or start is followed before saying it didn't finish.
const FOLLOW: Duration = Duration::from_secs(10 * 60);
/// After a stop script ends, how long the core may take to go.
const SETTLE: Duration = Duration::from_secs(20);
const STOP_TRIES: u32 = 3;

/// OpenClash as it is now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Look {
    /// uci `enable` is "1".
    pub enabled: bool,
    /// Its core's API answers.
    pub core_up: bool,
    /// procd runs its service; None from a gllinkd that can't say.
    pub service_up: Option<bool>,
}

impl Look {
    /// Wholly off: not set to run, no core, no service.
    pub fn off(&self) -> bool {
        !self.enabled && !self.core_up && self.service_up != Some(true)
    }
}

/// A turn on or off under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub on: bool,
    pub phase: String,
}

/// The switch and the status line.
pub fn shown(job: Option<&Job>, look: Look) -> (bool, String) {
    if let Some(j) = job {
        return (j.on, j.phase.clone());
    }
    let on = !look.off();
    let text = match (look.enabled, look.core_up, look.service_up) {
        (_, true, _) if !look.enabled => {
            "Running, though set to off. Turn it off to stop it.".to_owned()
        }
        (_, true, _) => String::new(), // "Running · …", from the core
        (true, false, Some(true)) => "Starting…".to_owned(),
        (true, false, _) => "Set to run, but not running. Turn it off, or on again.".to_owned(),
        (false, false, Some(true)) => "Stopping…".to_owned(),
        (false, false, _) => "Stopped".to_owned(),
    };
    (on, text)
}

/// Reads OpenClash's uci (for `enable` and the core's address) and asks the core and procd.
pub fn look(rpc: &Rpc) -> Result<Look, String> {
    let uci = rpc.request(
        "router.uci.show",
        json!({"config": "openclash"}),
        Duration::from_secs(15),
    )?;
    let get = |k: &str| uci[k].as_str().unwrap_or_default().to_owned();
    let port = get("config.cn_port").parse().unwrap_or(9090);
    let secret = get("config.dashboard_password");
    let core_up = http::Api::new(port, &secret).get("/version").is_ok();
    Ok(Look {
        enabled: get("config.enable") == "1",
        core_up,
        service_up: if core_up { Some(true) } else { service_up(rpc) },
    })
}

/// procd's word on the service; None from a gllinkd that doesn't know `status`.
pub fn service_up(rpc: &Rpc) -> Option<bool> {
    status(rpc).and_then(|v| v["running"].as_bool())
}

/// `router.service` `status`: `{running, instances, boot}`; None from an older gllinkd.
pub fn status(rpc: &Rpc) -> Option<Value> {
    rpc.request(
        "router.service",
        json!({"name": "openclash", "action": "status"}),
        Duration::from_secs(15),
    )
    .ok()
}

/// Turns OpenClash on or off and follows it until it is. `phase` says how it's going; `newer`
/// is true once another turn was asked for, and this one gives way. Returns what to say.
pub fn turn(rpc: &Rpc, on: bool, phase: &dyn Fn(&str), newer: &dyn Fn() -> bool) -> String {
    let set = rpc.request(
        "router.uci.set",
        json!({"config":"openclash","section":"config","option":"enable",
               "value": if on {"1"} else {"0"}}),
        Duration::from_secs(15),
    );
    if let Err(e) = set {
        return format!(
            "OpenClash didn't {}: {e}",
            if on { "start" } else { "stop" }
        );
    }
    if on {
        start(rpc, phase, newer)
    } else {
        stop(rpc, phase, newer)
    }
}

fn service(rpc: &Rpc, action: &str) -> Result<Value, String> {
    rpc.request(
        "router.service",
        json!({"name": "openclash", "action": action}),
        Duration::from_secs(130),
    )
}

/// The script ended (gllinkd answered with its exit code), rather than still running.
fn ended(v: &Result<Value, String>) -> bool {
    matches!(v, Ok(v) if !v["code"].is_null())
}

fn stop(rpc: &Rpc, phase: &dyn Fn(&str), newer: &dyn Fn() -> bool) -> String {
    let began = Instant::now();
    let mut last_err = None;
    for attempt in 1..=STOP_TRIES {
        phase(if attempt == 1 {
            "Stopping…"
        } else {
            "Stopping again: it started meanwhile…"
        });
        let r = service(rpc, "stop");
        if let Err(e) = &r {
            last_err = Some(e.clone());
        }
        if !ended(&r) {
            // Waiting for OpenClash's init lock: a start's setup still holds it.
            phase("Stopping: waiting for OpenClash to finish starting…");
        }
        let script_ended = ended(&r);
        let since = Instant::now();
        loop {
            if newer() {
                return String::new();
            }
            match look(rpc) {
                Ok(l) if l.off() => return "Stopped.".to_owned(),
                Ok(l) if l.enabled => {
                    // Set to run again from elsewhere (LuCI): not ours to undo.
                    return "OpenClash was turned on elsewhere meanwhile.".to_owned();
                }
                _ => {}
            }
            if began.elapsed() > FOLLOW || (script_ended && since.elapsed() > SETTLE) {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        if began.elapsed() > FOLLOW {
            break;
        }
    }
    match last_err {
        Some(e) => format!("OpenClash didn't stop: {e}"),
        None => "OpenClash is still running. Stop it in LuCI: Services → OpenClash.".to_owned(),
    }
}

/// Restarts OpenClash to apply a setting, and follows it until it's back. Only while it's set
/// to run: restarting a stopped OpenClash would start it.
pub fn restart(rpc: &Rpc, phase: &dyn Fn(&str), newer: &dyn Fn() -> bool) -> String {
    if matches!(look(rpc), Ok(l) if !l.enabled) {
        return "Saved: it applies when OpenClash is next on.".to_owned();
    }
    phase("Restarting to apply the change…");
    let r = service(rpc, "restart");
    follow_start(rpc, r, phase, newer)
}

fn start(rpc: &Rpc, phase: &dyn Fn(&str), newer: &dyn Fn() -> bool) -> String {
    phase("Starting…");
    let r = service(rpc, "start");
    follow_start(rpc, r, phase, newer)
}

/// After a start or restart: until the core answers, or OpenClash gives up.
fn follow_start(
    rpc: &Rpc,
    r: Result<Value, String>,
    phase: &dyn Fn(&str),
    newer: &dyn Fn() -> bool,
) -> String {
    if let Err(e) = &r {
        if e.starts_with("Not allowed") {
            return format!("OpenClash didn't start: {e}");
        }
    }
    let output = r
        .as_ref()
        .ok()
        .and_then(|v| v["output"].as_str())
        .unwrap_or_default()
        .to_owned();
    let began = Instant::now();
    let mut core_seen = false;
    loop {
        if newer() {
            return String::new();
        }
        if let Ok(l) = look(rpc) {
            if l.core_up {
                if !core_seen {
                    phase("Starting: setting up DNS and the firewall…");
                    core_seen = true;
                    // OpenClash's setup follows the core's first answer by a few seconds.
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
                return "Running.".to_owned();
            }
            if !l.enabled {
                // OpenClash gives up on a core that won't start, and turns itself off.
                return "OpenClash couldn't start, and turned itself off. Its log is in LuCI: Services → OpenClash.".to_owned();
            }
            if l.service_up == Some(false) && ended(&r) && began.elapsed() > Duration::from_secs(30)
            {
                let why = output.lines().last().unwrap_or("").trim();
                return format!(
                    "OpenClash didn't start{}. It's still set to run: turn it off, or on again.",
                    if why.is_empty() {
                        String::new()
                    } else {
                        format!(" ({why})")
                    }
                );
            }
        }
        if began.elapsed() > FOLLOW {
            return "OpenClash hasn't come up in 10 minutes, and is still set to run. Turn it off to stop it.".to_owned();
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(enabled: bool, core_up: bool, service_up: Option<bool>) -> Look {
        Look {
            enabled,
            core_up,
            service_up,
        }
    }

    /// Off only when nothing of OpenClash is left: as on the Mudi 7 on Dec 4 2026, set to run
    /// with its core up and its rules in, is On, whatever the last tap was.
    #[test]
    fn the_switch_is_off_only_when_openclash_is() {
        let s = |l| shown(None, l);
        assert_eq!(
            s(look(false, false, Some(false))),
            (false, "Stopped".into())
        );
        assert_eq!(s(look(false, false, None)), (false, "Stopped".into()));
        assert!(s(look(true, true, Some(true))).0);
        assert_eq!(
            s(look(true, false, Some(true))),
            (true, "Starting…".into()),
            "the core still loading, as at boot"
        );
        assert_eq!(
            s(look(true, false, Some(false))),
            (
                true,
                "Set to run, but not running. Turn it off, or on again.".into()
            ),
            "would start at the next boot"
        );
        assert_eq!(
            s(look(false, true, Some(true))),
            (
                true,
                "Running, though set to off. Turn it off to stop it.".into()
            )
        );
        assert_eq!(
            s(look(false, false, Some(true))),
            (true, "Stopping…".into())
        );
    }

    #[test]
    fn a_turn_under_way_shows_where_it_is() {
        let job = Job {
            on: false,
            phase: "Stopping: waiting for OpenClash to finish starting…".into(),
        };
        assert_eq!(
            shown(Some(&job), look(true, true, Some(true))),
            (false, job.phase.clone())
        );
    }

    #[test]
    fn a_script_still_running_hasnt_ended() {
        assert!(ended(&Ok(json!({"code": 0, "output": ""}))));
        assert!(!ended(&Ok(json!({"code": null, "running": true}))));
        assert!(!ended(&Err("timed out".into())));
    }
}
