//! Refuses a runtime `env` read of a service that no enabled branch declares.
//!
//! The flat symbol namespace binds every service for build-time `arg` evaluation, so an `env` value
//! naming a service declared only under an inactive `on` branch would otherwise resolve to an
//! address nothing listens on. [`each_enabled`] decides which services and `env` entries the
//! feature set enables; this pass refuses each read of a service outside that set.

use std::collections::BTreeSet;

use crate::ast::{EnvItem, Forkfile, ImageItem, TopItem};
use crate::check::{SymbolKind, SymbolTable};
use crate::diag::{Diagnostic, Diagnostics};
use crate::expr::Expr;
use crate::gate::each_enabled;

use super::FeatureSet;
use super::values::property_reads;

impl Forkfile {
    /// Every runtime `env` read under `features` of a service that no enabled branch declares.
    ///
    /// Empty when each read resolves. An entry inside a disabled branch is never visited, so a
    /// reference there is never refused.
    #[must_use]
    pub fn inactive_service_reads_with(&self, features: &FeatureSet) -> Diagnostics {
        // The symbol table is never feature-gated: duplicate and shape diagnostics are the
        // checker's job, so this pass only decides which declared services are active.
        let symbols = SymbolTable::from_document(self, &mut Diagnostics::new());
        let active = enabled_services(&self.items.items, features);
        let mut diagnostics = Diagnostics::new();
        for value in enabled_env_values(&self.items.items, features) {
            for (base, prop, span) in property_reads(value) {
                let declared = symbols
                    .get(base)
                    .is_some_and(|symbol| symbol.kind == SymbolKind::Service);
                if declared && !active.contains(base) {
                    diagnostics.push(Diagnostic::new(
                        span,
                        format!(
                            "`{base}.{prop}` points at service `{base}`, which is not active on this branch"
                        ),
                        format!("declare '{base}' for the active features, or drop the value"),
                    ));
                }
            }
        }
        diagnostics
    }

    /// The one refusal a world boot or `env` read takes: the first inactive read, as one
    /// `Forkfile:L:C: message` line followed by `next: remedy`.
    ///
    /// # Errors
    ///
    /// Returns the rendered first refusal when any runtime `env` read targets an inactive service.
    pub fn refuse_inactive_reads(&self, features: &FeatureSet) -> Result<(), String> {
        let diagnostics = self.inactive_service_reads_with(features);
        match diagnostics.first() {
            None => Ok(()),
            Some(diagnostic) => Err(format!(
                "Forkfile:{}:{}: {}\nnext: {}",
                diagnostic.span.line(),
                diagnostic.span.col(),
                diagnostic.message,
                diagnostic.next
            )),
        }
    }
}

/// The id of every service declared under an enabled branch.
fn enabled_services(items: &[TopItem], features: &FeatureSet) -> BTreeSet<String> {
    let mut services = BTreeSet::new();
    each_enabled(items, features, &mut |item| {
        if let TopItem::Image(image) = item {
            each_enabled(&image.body.items, features, &mut |item| {
                if let ImageItem::Service(service) = item {
                    services.insert(service.id.clone());
                }
            });
        }
    });
    services
}

/// The value expression of every `env` entry under an enabled branch, top-level or per image.
fn enabled_env_values<'a>(items: &'a [TopItem], features: &FeatureSet) -> Vec<&'a Expr> {
    let mut values = Vec::new();
    each_enabled(items, features, &mut |item| match item {
        TopItem::Env(env) => collect_entries(&env.entries.items, features, &mut values),
        TopItem::Image(image) => each_enabled(&image.body.items, features, &mut |item| {
            if let ImageItem::Env(env) = item {
                collect_entries(&env.entries.items, features, &mut values);
            }
        }),
        _ => {}
    });
    values
}

fn collect_entries<'a>(items: &'a [EnvItem], features: &FeatureSet, values: &mut Vec<&'a Expr>) {
    each_enabled(items, features, &mut |item| {
        if let EnvItem::Entry(entry) = item {
            values.push(&entry.value);
        }
    });
}
