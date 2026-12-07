//! The front-door probe for `upgrade_handover_live`. Every probe goes through the daemon's ingress
//! and is classified as `200`, a front-door refusal, or any other failure. The zero-gap rule is a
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
    /// The front door (`daemon.sock`) refused or had no socket: never legal during a handover.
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

/// Every probe a handover run made, with its offset from the handover's start, in order.
pub struct Verdict {
    pub samples: Vec<(u64, Probe)>,
}

/// The zero-gap rule, as a pure function: every probe of the timeline must answer `200`. A refused
/// connect, a non-200 answer, and any other failure all break it.
///
/// # Errors
///
/// Names the first probe that was not `200`, with the sample count and the first ten samples.
pub fn require_clean(samples: &[(u64, Probe)]) -> Result<(), String> {
    if samples.is_empty() {
        return Err("no probe was made, so nothing shows the front door stayed up".to_owned());
    }
    match samples.iter().find(|(_, probe)| *probe != Probe::Ok200) {
        None => Ok(()),
        Some((at, probe)) => Err(format!(
            "probe at {at} ms was not 200: {probe:?}; {} probes, first ten: {:?}",
            samples.len(),
            samples.iter().take(10).collect::<Vec<_>>()
        )),
    }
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

#[cfg(test)]
mod tests {
    use super::{Probe, require_clean};

    /// The zero-gap rule fails on one refused connect, and the failure names its offset.
    #[test]
    fn one_refused_probe_fails_the_zero_gap_rule() {
        let clean = vec![(0, Probe::Ok200), (50, Probe::Ok200)];
        assert_eq!(require_clean(&clean), Ok(()));
        let refused = vec![
            (0, Probe::Ok200),
            (
                50,
                Probe::FrontDoorRefused("connect daemon.sock: Connection refused".to_owned()),
            ),
            (100, Probe::Ok200),
        ];
        let error = require_clean(&refused).expect_err("a refused connect fails the rule");
        assert!(error.contains("probe at 50 ms was not 200"), "{error}");
    }
}
