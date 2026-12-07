//! The Idle gate: whether an `up` may skip the reconcile and only heal or report `up to date`.

/// The four facts that decide Idle, named so no call site passes a bare `bool` by position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IdleGate {
    /// `--no-cache` always re-plans and rebuilds, so it is never Idle.
    pub(super) no_cache: bool,
    /// The live world's leased head equals the head planned for this checkout.
    pub(super) head_matches: bool,
    /// Every service the `Forkfile` declares already wrote its pod bundle.
    pub(super) bundled: bool,
    /// Every world-owned `uv` env still exists on disk (a deleted venv re-syncs, never `up to date`).
    pub(super) envs_ready: bool,
}

impl IdleGate {
    /// Whether the `up` stays Idle: a warm, matching world with every bundle and venv present.
    #[must_use]
    pub(super) fn is_idle(&self) -> bool {
        !self.no_cache && self.head_matches && self.bundled && self.envs_ready
    }
}

#[cfg(test)]
mod tests {
    use super::IdleGate;

    /// A matching head is Idle only with a warm cache and every declared service bundled.
    #[test]
    fn no_cache_never_idles_even_with_a_matching_head() {
        let gate = |no_cache, head_matches, bundled, envs_ready| IdleGate {
            no_cache,
            head_matches,
            bundled,
            envs_ready,
        };
        assert!(
            gate(false, true, true, true).is_idle(),
            "a warm matching world is Idle"
        );
        assert!(
            !gate(false, true, true, false).is_idle(),
            "a deleted uv env under a matching head re-syncs, never `up to date`"
        );
        assert!(
            !gate(true, true, true, true).is_idle(),
            "`--no-cache` always re-plans and rebuilds"
        );
        assert!(
            !gate(false, false, true, true).is_idle(),
            "a changed head reconciles"
        );
        assert!(
            !gate(false, true, false, true).is_idle(),
            "a missing bundle reconciles"
        );
    }
}
