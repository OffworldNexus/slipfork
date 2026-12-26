//! Expression and typed resource-property evaluation.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{BucketPolicy, secret_property};
use crate::check::SymbolKind;
use crate::expr::{Expr, ExprKind, GeneratorSpec, InterpPart};
use crate::span::Span;

/// The loopback port a `valkey` resource serves inside the world namespace.
pub const VALKEY_PORT: u16 = 6379;

/// The loopback port a `postgres` resource serves inside the world namespace.
pub const POSTGRES_PORT: u16 = 5432;

/// Symbol metadata needed to evaluate `<base>.<prop>` inside one world.
#[derive(Debug, Clone)]
pub(super) enum BoundSymbol {
    Postgres {
        first_db: String,
    },
    Database {
        name: String,
    },
    Valkey,
    S3 {
        bucket: String,
        policy: BucketPolicy,
    },
    Cdn {
        bucket: String,
    },
    Domain {
        id: String,
        primary: bool,
    },
    Service {
        name: String,
        port: Option<u16>,
    },
}

impl BoundSymbol {
    fn is_secret_property(&self, property: &str) -> bool {
        match self {
            Self::S3 { policy, .. } => secret_property(SymbolKind::S3, *policy, property),
            Self::Postgres { .. } | Self::Database { .. } => {
                secret_property(SymbolKind::Postgres, BucketPolicy::Private, property)
            }
            Self::Valkey | Self::Cdn { .. } | Self::Domain { .. } | Self::Service { .. } => false,
        }
    }
}

/// A secret resolver: `(key, generator)`, already bound to one component.
pub(super) type SecretLookup<'a> = dyn Fn(&str, Option<&GeneratorSpec>) -> Option<String> + 'a;

/// A variable resolver: `(key, generator)`.
pub(super) type VarLookup<'a> = dyn Fn(&str, Option<&GeneratorSpec>) -> Option<String> + 'a;

pub(super) fn is_tainted(expr: &Expr, symbols: &BTreeMap<String, BoundSymbol>) -> bool {
    match &expr.kind {
        ExprKind::Secret(_) | ExprKind::GeneratedSecret { .. } | ExprKind::Random(_) => true,
        ExprKind::Interpolated(parts) => parts.iter().any(|part| match part {
            InterpPart::Expr(inner) => is_tainted(inner, symbols),
            InterpPart::Text(_) => false,
        }),
        ExprKind::Property { base, prop } => symbols
            .get(base)
            .is_some_and(|symbol| symbol.is_secret_property(prop)),
        ExprKind::Fallback(left, right) | ExprKind::Concat(left, right) => {
            is_tainted(left, symbols) || is_tainted(right, symbols)
        }
        _ => false,
    }
}

/// Every `<base>.<prop>` read in `expr`, in source order, including inside interpolations and `??`.
pub(super) fn property_reads(expr: &Expr) -> Vec<(&str, &str, Span)> {
    let mut reads = Vec::new();
    collect_property_reads(expr, &mut reads);
    reads
}

fn collect_property_reads<'a>(expr: &'a Expr, reads: &mut Vec<(&'a str, &'a str, Span)>) {
    match &expr.kind {
        ExprKind::Property { base, prop } => reads.push((base.as_str(), prop.as_str(), expr.span)),
        ExprKind::Interpolated(parts) => {
            for part in parts {
                if let InterpPart::Expr(inner) = part {
                    collect_property_reads(inner, reads);
                }
            }
        }
        ExprKind::Not(inner) => collect_property_reads(inner, reads),
        ExprKind::And(left, right)
        | ExprKind::Or(left, right)
        | ExprKind::Concat(left, right)
        | ExprKind::Fallback(left, right) => {
            collect_property_reads(left, reads);
            collect_property_reads(right, reads);
        }
        _ => {}
    }
}

/// The scope one value walk resolves in: the world and scheme, the bound symbols, and the
/// component's `secret(...)` and `var(...)` lookups.
pub(super) struct ValueScope<'a> {
    pub(super) world: &'a str,
    pub(super) scheme: &'a str,
    pub(super) symbols: &'a BTreeMap<String, BoundSymbol>,
    pub(super) secret_lookup: &'a SecretLookup<'a>,
    pub(super) var_lookup: &'a VarLookup<'a>,
}

impl ValueScope<'_> {
    /// Evaluates `expr` to its runtime string, or `None` when a symbol, secret, or variable it reads
    /// has no value.
    pub(super) fn eval(&self, expr: &Expr) -> Option<String> {
        match &expr.kind {
            ExprKind::String(text) => Some(text.clone()),
            ExprKind::Interpolated(parts) => {
                let mut out = String::new();
                for part in parts {
                    match part {
                        InterpPart::Text(text) => out.push_str(text),
                        InterpPart::Expr(inner) => out.push_str(&self.eval(inner)?),
                    }
                }
                Some(out)
            }
            ExprKind::Bool(value) => Some(value.to_string()),
            ExprKind::Int(value) => Some(value.to_string()),
            ExprKind::Concat(left, right) => {
                let l = self.eval(left)?;
                let r = self.eval(right)?;
                Some(format!("{l}{r}"))
            }
            ExprKind::Fallback(left, right) => self.eval(left).or_else(|| self.eval(right)),
            ExprKind::Var(name) => (self.var_lookup)(name, None),
            ExprKind::GeneratedVar {
                key: name,
                generator,
            } => (self.var_lookup)(name, Some(generator)),
            ExprKind::Secret(secret_name) => (self.secret_lookup)(secret_name, None),
            ExprKind::GeneratedSecret {
                key: secret_name,
                generator,
            } => (self.secret_lookup)(secret_name, Some(generator)),
            ExprKind::Random(_) => {
                unreachable!("a standalone generator is rejected by the static checker")
            }
            ExprKind::Property { base, prop } if base == "self" => {
                self_property(prop, self.world, self.scheme)
            }
            ExprKind::Property { base, prop } => {
                eval_property(self.symbols.get(base)?, prop, self.world)
            }
            _ => None,
        }
    }
}

fn self_property(prop: &str, world: &str, scheme: &str) -> Option<String> {
    let domain = format!("{world}.localhost");
    match prop {
        "domain" => Some(domain),
        "url" => Some(format!("{scheme}://{domain}")),
        "scheme" => Some(scheme.to_owned()),
        _ => None,
    }
}

fn eval_property(symbol: &BoundSymbol, prop: &str, world: &str) -> Option<String> {
    match symbol {
        BoundSymbol::Postgres { first_db } => pg_prop(first_db, prop),
        BoundSymbol::Database { name } => pg_prop(name, prop),
        BoundSymbol::Valkey => match prop {
            "url" => Some(format!("redis://127.0.0.1:{VALKEY_PORT}/0")),
            "host" => Some("127.0.0.1".to_owned()),
            "port" => Some(VALKEY_PORT.to_string()),
            _ => None,
        },
        BoundSymbol::S3 { bucket, .. } => match prop {
            "url" => Some(format!("http://{bucket}.{world}.localhost")),
            "endpoint" => Some("http://127.0.0.1:8333".to_owned()),
            "bucket" => Some(bucket.clone()),
            "access_key" => Some("slipfork".to_owned()),
            "secret_key" => Some(format!("slipfork-{world}-s3")),
            _ => None,
        },
        BoundSymbol::Cdn { bucket } => match prop {
            "domain" => Some(format!("{bucket}.{world}.localhost")),
            "url" => Some(format!("http://{bucket}.{world}.localhost")),
            _ => None,
        },
        BoundSymbol::Service { name, port } => match prop {
            "private_host" => port.map(|_| "127.0.0.1".to_owned()),
            "port" => port.map(|value| value.to_string()),
            "private_url" => port.map(|value| format!("http://127.0.0.1:{value}")),
            "name" => Some(name.clone()),
            _ => None,
        },
        BoundSymbol::Domain { id, primary } => {
            let host = if *primary {
                format!("{world}.localhost")
            } else {
                format!("{id}.{world}.localhost")
            };
            match prop {
                "name" => Some(host),
                _ => None,
            }
        }
    }
}

fn pg_prop(db: &str, prop: &str) -> Option<String> {
    match prop {
        "url" => Some(format!(
            "postgresql://postgres@127.0.0.1:{POSTGRES_PORT}/{db}"
        )),
        "host" => Some("127.0.0.1".to_owned()),
        "port" => Some(POSTGRES_PORT.to_string()),
        "name" => Some(db.to_owned()),
        "user" => Some("postgres".to_owned()),
        "password" => Some(String::new()),
        _ => None,
    }
}

/// Adds `name` and its declared implications to `active`, never entering a name in `skip`.
///
/// Insertion doubles as the cycle guard: a name already present stops the walk.
pub(super) fn expand_feature(
    name: &str,
    groups: &BTreeMap<String, Vec<String>>,
    active: &mut BTreeSet<String>,
    skip: &BTreeSet<String>,
) {
    if skip.contains(name) || !active.insert(name.to_owned()) {
        return;
    }
    if let Some(children) = groups.get(name) {
        for child in children {
            expand_feature(child, groups, active, skip);
        }
    }
}
