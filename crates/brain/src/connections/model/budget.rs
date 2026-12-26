//! A cap on model requests for live checks, from debug launch arguments or environment.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use kumochi_protocol::constants::{
    LIVE_BUDGET_ENV, LIVE_KEY_CATALOG_BUDGET_ENV, LIVE_KEY_MESSAGES_BUDGET_ENV, live_budget_count,
};

/// The model requests this process may still send. Clones share one count, so a caller that
/// hands the budget on can still read what was reserved.
#[derive(Clone, Debug, Default)]
pub struct Budget {
    limit: Option<u32>,
    used: Arc<AtomicU32>,
}

/// The two hosted send gates' process budgets. A parent-bound launch gives both the same
/// counter; the detached route keeps each environment variable's independent allowance.
pub(crate) struct HostedBudgets {
    pub(crate) responses: Budget,
    pub(crate) messages: Budget,
}

impl HostedBudgets {
    pub(crate) fn detached() -> Self {
        Self {
            responses: Budget::from_env(),
            messages: Budget::messages_from_env(),
        }
    }

    pub(crate) fn shared(budget: Budget) -> Self {
        Self {
            responses: budget.clone(),
            messages: budget,
        }
    }
}

impl Budget {
    /// The cap the live-budget variable sets in a debug build; none in a release build.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_var(LIVE_BUDGET_ENV)
    }

    pub(crate) fn messages_from_env() -> Self {
        Self::from_var(LIVE_KEY_MESSAGES_BUDGET_ENV)
    }

    /// The cap `var` sets in a debug build; none in a release build.
    #[must_use]
    pub fn from_var(var: &str) -> Self {
        if !cfg!(debug_assertions) {
            return Self::default();
        }
        Self::limited(limit(std::env::var(var).ok().as_deref()))
    }

    /// At most `limit` requests, or any number.
    #[must_use]
    pub fn limited(limit: Option<u32>) -> Self {
        Self {
            limit,
            used: Arc::new(AtomicU32::new(0)),
        }
    }

    pub(crate) fn limit(&self) -> Option<u32> {
        self.limit
    }

    #[cfg(any(test, debug_assertions))]
    pub(crate) fn spent(&self) -> u32 {
        self.used.load(Ordering::SeqCst)
    }

    /// Takes one request from the budget; `false` once it's spent.
    pub fn reserve(&self) -> bool {
        let Some(limit) = self.limit else {
            return true;
        };
        self.used
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |used| {
                (used < limit).then(|| used + 1)
            })
            .is_ok()
    }
}

/// The key budgets a shell this brain starts must carry, given which variables this brain has.
/// While this debug brain has either key budget, both are zero for the shell, so a brain that
/// shell starts gets no slice of its own; zero, not removal, since an absent variable means no cap.
/// Anything else, and every release brain, hands on nothing.
#[must_use]
pub fn handed_on(present: impl Fn(&str) -> bool) -> &'static [(&'static str, &'static str)] {
    const SPENT: [(&str, &str); 2] = [
        (LIVE_KEY_CATALOG_BUDGET_ENV, "0"),
        (LIVE_KEY_MESSAGES_BUDGET_ENV, "0"),
    ];
    if cfg!(debug_assertions) && SPENT.iter().any(|&(name, _)| present(name)) {
        &SPENT
    } else {
        &[]
    }
}

/// The variable's cap; a value that isn't a count allows nothing.
fn limit(value: Option<&str>) -> Option<u32> {
    value.map(|value| live_budget_count(value).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::{Budget, Ordering, limit};

    #[test]
    fn the_variable_sets_the_cap_and_garbage_allows_nothing() {
        assert_eq!(limit(None), None);
        assert_eq!(limit(Some("2")), Some(2));
        assert_eq!(limit(Some(" 3 ")), Some(3));
        assert_eq!(limit(Some("two")), Some(0));
        assert_eq!(limit(Some("0")), Some(0));
        assert_eq!(limit(Some("-1")), Some(0));
    }

    #[test]
    fn the_largest_budget_refuses_without_overflow_when_spent() {
        let budget = Budget::limited(Some(u32::MAX));
        budget.used.store(u32::MAX - 1, Ordering::SeqCst);
        assert!(budget.reserve());
        assert!(!budget.reserve());
        assert_eq!(budget.spent(), u32::MAX);
    }
}
