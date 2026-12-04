//! The swap-window probe for `upgrade_handover_live`. Every probe goes through the daemon's ingress
//! and is classified as `200`, a front-door refusal, or any other failure. The window rule is a
//! pure function over the probe timeline, so it is proven locally without the droplet.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::handover_lab::LabEnv;
use crate::ingress_probe::{ExchangeError, ingress_exchange_checked};

/// One probe of `http://<world>.localhost/` through the daemon's ingress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// The world answered `200`.
    Ok200,
    /// The front door (`daemon.sock`) refused or had no socket: legal only inside the swap window.
    FrontDoorRefused(String),
    /// Any other answer or failure: never legal.
    Failed(String),
}

/// One request through the daemon's ingress, the route a browser takes to
/// `http://<world>.localhost`. A pod's port is not on host loopback, so a `127.0.0.1` probe is
/// never the world.
pub fn probe_world(env: &LabEnv, world: &str) -> Probe {
    let request = format!("GET / HTTP/1.1\r\nHost: {world}.localhost\r\nConnection: close\r\n\r\n");
    match ingress_exchange_checked(&env.runtime, &request) {
        Ok(response) if response.starts_with("HTTP/1.1 200") => Probe::Ok200,
        Ok(response) => Probe::Failed(format!(
            "answered {:?}",
            response.lines().next().unwrap_or("<empty answer>")
        )),
        Err(ExchangeError::FrontDoor(error))
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
            ) =>
        {
            Probe::FrontDoorRefused(error.to_string())
        }
        Err(ExchangeError::FrontDoor(error)) => Probe::Failed(format!("front door: {error}")),
        Err(ExchangeError::Step(detail)) => Probe::Failed(detail),
    }
}

/// Polls the world's URL until it answers `200` or `limit` passes, and returns the last probe.
/// The `up` that booted the world already waited for ready; this only absorbs a first request
/// that races the ingress registration. It never accepts a non-200 answer.
pub fn wait_for_200(env: &LabEnv, world: &str, limit: Duration) -> Probe {
    let deadline = Instant::now() + limit;
    loop {
        let probe = probe_world(env, world);
        if probe == Probe::Ok200 || Instant::now() >= deadline {
            return probe;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// The swap window one handover measured, in milliseconds from the handover's start (offset 0,
/// taken just before `up` launches, so the measured width is an upper bound on the real gap).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// Offset of the first refused probe; `None` when the front door never refused.
    pub first_refusal_ms: Option<u64>,
    /// Offset of the first `200` after the first refusal: the window's end. `0` without refusals.
    pub end_ms: u64,
    /// Refused probes inside the window.
    pub refused: usize,
}

/// Judges one run's probes against the swap-window rule, as a pure function.
///
/// Refusals of the front door are allowed only before the window's end, the first `200` after the
/// first refusal. That end must fall within `budget_ms` of the handover's start, every probe at or
/// after it must answer `200`, and any probe that failed any other way fails the run.
///
/// # Errors
///
/// Names the first rule a probe broke.
pub fn judge_window(samples: &[(u64, Probe)], budget_ms: u64) -> Result<Window, String> {
    if let Some((at, probe)) = samples
        .iter()
        .find(|(_, probe)| matches!(probe, Probe::Failed(_)))
    {
        return Err(format!(
            "probe at {at} ms failed outside the window rule: {probe:?}"
        ));
    }
    let Some(first_refusal) = samples
        .iter()
        .find(|(_, probe)| matches!(probe, Probe::FrontDoorRefused(_)))
        .map(|(at, _)| *at)
    else {
        return Ok(Window {
            first_refusal_ms: None,
            end_ms: 0,
            refused: 0,
        });
    };
    let Some(end) = samples
        .iter()
        .find(|(at, probe)| *at > first_refusal && *probe == Probe::Ok200)
        .map(|(at, _)| *at)
    else {
        return Err(format!(
            "the front door refused at {first_refusal} ms and never answered 200 after it"
        ));
    };
    if end > budget_ms {
        return Err(format!(
            "the swap window ended at {end} ms, over the {budget_ms} ms bound"
        ));
    }
    if let Some((at, probe)) = samples
        .iter()
        .find(|(at, probe)| *at >= end && *probe != Probe::Ok200)
    {
        return Err(format!(
            "probe at {at} ms is after the window (ended at {end} ms) and was not 200: {probe:?}"
        ));
    }
    let refused = samples
        .iter()
        .filter(|(at, probe)| *at < end && matches!(probe, Probe::FrontDoorRefused(_)))
        .count();
    Ok(Window {
        first_refusal_ms: Some(first_refusal),
        end_ms: end,
        refused,
    })
}

/// Every probe a handover run made, with its offset from the handover's start, in order.
pub struct Verdict {
    pub samples: Vec<(u64, Probe)>,
}

/// Probes the world's URL through the ingress on a thread until stopped; offsets count from
/// `epoch`, the handover's start.
pub struct Prober {
    stop: Arc<AtomicBool>,
    handle: thread::JoinHandle<Verdict>,
}

impl Prober {
    pub fn start(env: &LabEnv, world: &str, epoch: Instant) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let env = env.clone();
        let world = world.to_owned();
        let handle = thread::spawn(move || {
            let mut verdict = Verdict {
                samples: Vec::new(),
            };
            while !flag.load(Ordering::SeqCst) {
                let at = u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
                verdict.samples.push((at, probe_world(&env, &world)));
                thread::sleep(Duration::from_millis(50));
            }
            verdict
        });
        Self { stop, handle }
    }

    /// Stops the probe and returns every sample it took.
    pub fn finish(self) -> Verdict {
        self.stop.store(true, Ordering::SeqCst);
        self.handle.join().expect("the probe thread")
    }
}
