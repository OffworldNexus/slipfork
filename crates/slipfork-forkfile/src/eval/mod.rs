//! Feature-aware runtime evaluation for `arg`, `env`, `stage`, and app domains.
//!
//! Pure AST evaluation: the caller injects the world name, the scheme, and secret/var resolvers;
//! this module never reads `std::env` or touches the filesystem. Feature resolution itself lives in
//! [`features`].

mod env;
mod features;
mod values;

use std::collections::BTreeMap;

pub use features::{FeatureEdit, FeatureSet};
pub use values::{POSTGRES_PORT, VALKEY_PORT};

use crate::ast::{
    ActiveBody, Forkfile, Image, ImageItem, On, OnBody, PostgresItem, S3Item, ServiceItem, TopItem,
};
use crate::expr::{Expr, GeneratorSpec};
use values::{BoundSymbol, eval_expr, is_tainted};

/// A component-scoped `secret(key, generator)` resolver.
pub type SecretResolver<'a> = dyn Fn(&str, &str, Option<&GeneratorSpec>) -> Option<String> + 'a;

/// A `var(key, generator)` resolver.
pub type VarResolver<'a> = dyn Fn(&str, Option<&GeneratorSpec>) -> Option<String> + 'a;

/// Injected secret and variable resolvers for one world evaluation.
pub struct Resolvers<'a> {
    /// Resolves `secret(key, generator)` for the component that declared it.
    pub secret: &'a SecretResolver<'a>,
    /// Resolves `var(key, generator)`.
    pub var: &'a VarResolver<'a>,
}

/// The body an `on` node selects under `features`.
fn active<'a, I>(on: &'a On<I>, features: &FeatureSet) -> Option<ActiveBody<'a, I>> {
    let mut matches = |expr: &Expr| features.matches(expr);
    on.active_body(&mut matches)
}

impl Forkfile {
    /// Declared top-level app `domain <id>` names enabled by `features`.
    #[must_use]
    pub fn app_domains_with(&self, features: &FeatureSet) -> Vec<&str> {
        let mut out = Vec::new();
        for item in &self.items.items {
            collect_app_domains(item, features, &mut out);
        }
        out
    }

    /// Declared top-level app `domain <id>` names active under default features.
    #[must_use]
    pub fn app_domains(&self) -> Vec<&str> {
        self.app_domains_with(&self.default_features())
    }

    /// The first declared app `domain <id>` enabled by `features`; it **is** the primary authority.
    #[must_use]
    pub fn primary_domain_with(&self, features: &FeatureSet) -> Option<&str> {
        self.app_domains_with(features).first().copied()
    }

    /// The first app `domain <id>`; it **is** the primary `<world>.localhost` authority.
    #[must_use]
    pub fn primary_domain(&self) -> Option<&str> {
        self.primary_domain_with(&self.default_features())
    }

    /// Evaluates build-time `arg` bindings for `image_id` in `world` under `features`.
    ///
    /// The symbol namespace is flat and feature-independent, exactly as [`crate::check`] declares
    /// it, and a service's `port` only counts when declared unconditionally. Together that means
    /// every `arg` expression the checker accepts has a value here: nothing is ever silently
    /// dropped, even for a resource or service declared inside an `on` branch.
    #[must_use]
    pub fn eval_image_args_with(
        &self,
        world: &str,
        scheme: &str,
        image_id: &str,
        features: &FeatureSet,
    ) -> BTreeMap<String, String> {
        let symbols = self.bound_symbols(features);
        let mut args = BTreeMap::new();
        if let Some(image) = find_image(&self.items.items, image_id, features) {
            collect_image_args(
                &image.body.items,
                features,
                &symbols,
                world,
                scheme,
                &mut args,
            );
        }
        args
    }

    /// Evaluates build-time `arg` bindings for `image_id` in `world` under default features.
    #[must_use]
    pub fn eval_image_args(
        &self,
        world: &str,
        scheme: &str,
        image_id: &str,
    ) -> BTreeMap<String, String> {
        self.eval_image_args_with(world, scheme, image_id, &self.default_features())
    }

    /// Evaluates target `stage <name>` for `image_id` under `features`, when active.
    #[must_use]
    pub fn eval_image_stage_with(&self, image_id: &str, features: &FeatureSet) -> Option<String> {
        let image = find_image(&self.items.items, image_id, features)?;
        let mut stage = None;
        collect_image_stage(&image.body.items, features, &mut stage);
        stage
    }

    /// Evaluates target `stage <name>` for `image_id` under default features, when active.
    #[must_use]
    pub fn eval_image_stage(&self, image_id: &str) -> Option<String> {
        self.eval_image_stage_with(image_id, &self.default_features())
    }

    /// Evaluates every runtime `env` variable for every component under `features`.
    #[must_use]
    pub fn eval_all_env_with_features(
        &self,
        world: &str,
        scheme: &str,
        resolvers: &Resolvers<'_>,
        features: &FeatureSet,
    ) -> BTreeMap<String, BTreeMap<String, (String, bool)>> {
        let symbols = self.bound_symbols(features);
        let mut raw_groups: BTreeMap<String, Vec<(String, Expr)>> = BTreeMap::new();
        for item in &self.items.items {
            env::collect_env_groups(item, features, &mut raw_groups);
        }
        let mut out: BTreeMap<String, BTreeMap<String, (String, bool)>> = BTreeMap::new();
        for (group, entries) in &raw_groups {
            let mut map = BTreeMap::new();
            let secret = |key: &str, generator: Option<&GeneratorSpec>| {
                (resolvers.secret)(group, key, generator)
            };
            let var =
                |key: &str, generator: Option<&GeneratorSpec>| (resolvers.var)(key, generator);
            for (key, expr) in entries {
                if let Some(val) = eval_expr(expr, world, scheme, &symbols, &secret, &var) {
                    map.insert(key.clone(), (val, is_tainted(expr, &symbols)));
                }
            }
            out.insert(group.clone(), map);
        }
        env::collect_components(
            &self.items.items,
            features,
            &symbols,
            &raw_groups,
            world,
            scheme,
            resolvers,
            &mut out,
        );
        out
    }

    /// Evaluates every runtime `env` variable for every component under default features.
    #[must_use]
    pub fn eval_all_env_with(
        &self,
        world: &str,
        scheme: &str,
        resolvers: &Resolvers<'_>,
    ) -> BTreeMap<String, BTreeMap<String, (String, bool)>> {
        self.eval_all_env_with_features(world, scheme, resolvers, &self.default_features())
    }

    fn bound_symbols(&self, features: &FeatureSet) -> BTreeMap<String, BoundSymbol> {
        let mut map = BTreeMap::new();
        let mut saw_domain = false;
        for item in &self.items.items {
            collect_symbols(item, features, &mut saw_domain, &mut map);
        }
        map
    }
}

fn collect_app_domains<'a>(item: &'a TopItem, features: &FeatureSet, out: &mut Vec<&'a str>) {
    match item {
        TopItem::Domain(domain) => out.push(&domain.id),
        TopItem::On(on) => {
            if let Some(body) = active(on, features) {
                match body {
                    ActiveBody::Inline(inner) => collect_app_domains(inner, features, out),
                    ActiveBody::Block(block) => {
                        for inner in &block.items {
                            collect_app_domains(inner, features, out);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn find_image<'a>(items: &'a [TopItem], id: &str, features: &FeatureSet) -> Option<&'a Image> {
    for item in items {
        match item {
            TopItem::Image(image) if image.id == id => return Some(image),
            TopItem::On(on) => {
                if let Some(body) = active(on, features) {
                    match body {
                        ActiveBody::Inline(inner) => {
                            if let Some(found) =
                                find_image(std::slice::from_ref(inner), id, features)
                            {
                                return Some(found);
                            }
                        }
                        ActiveBody::Block(block) => {
                            if let Some(found) = find_image(&block.items, id, features) {
                                return Some(found);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn collect_image_args(
    items: &[ImageItem],
    features: &FeatureSet,
    symbols: &BTreeMap<String, BoundSymbol>,
    world: &str,
    scheme: &str,
    args: &mut BTreeMap<String, String>,
) {
    let secret = |_: &str, _: Option<&GeneratorSpec>| None;
    let var = |_: &str, _: Option<&GeneratorSpec>| None;
    for item in items {
        match item {
            ImageItem::Arg(decl) => {
                if let Some(val) = eval_expr(&decl.value, world, scheme, symbols, &secret, &var) {
                    args.insert(decl.key.clone(), val);
                }
            }
            ImageItem::ArgBlock(block) => {
                for decl in &block.args.items {
                    if let Some(val) = eval_expr(&decl.value, world, scheme, symbols, &secret, &var)
                    {
                        args.insert(decl.key.clone(), val);
                    }
                }
            }
            ImageItem::On(on) => {
                if let Some(body) = active(on, features) {
                    match body {
                        ActiveBody::Inline(inner) => collect_image_args(
                            std::slice::from_ref(inner),
                            features,
                            symbols,
                            world,
                            scheme,
                            args,
                        ),
                        ActiveBody::Block(block) => {
                            collect_image_args(
                                &block.items,
                                features,
                                symbols,
                                world,
                                scheme,
                                args,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_image_stage(items: &[ImageItem], features: &FeatureSet, stage: &mut Option<String>) {
    for item in items {
        match item {
            ImageItem::Stage(name) => *stage = Some(name.clone()),
            ImageItem::On(on) => {
                if let Some(body) = active(on, features) {
                    match body {
                        ActiveBody::Inline(inner) => {
                            collect_image_stage(std::slice::from_ref(inner), features, stage);
                        }
                        ActiveBody::Block(block) => {
                            collect_image_stage(&block.items, features, stage);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_symbols(
    item: &TopItem,
    features: &FeatureSet,
    saw_domain: &mut bool,
    map: &mut BTreeMap<String, BoundSymbol>,
) {
    match item {
        TopItem::Domain(domain) => {
            let primary = !*saw_domain;
            *saw_domain = true;
            map.insert(
                domain.id.clone(),
                BoundSymbol::Domain {
                    id: domain.id.clone(),
                    primary,
                },
            );
        }
        TopItem::Postgres(pg) => {
            let mut dbs = Vec::new();
            collect_pg_dbs(&pg.body.items, &mut dbs);
            for db in &dbs {
                map.insert(db.clone(), BoundSymbol::Database { name: db.clone() });
            }
            let first_db = dbs.into_iter().next().unwrap_or_else(|| pg.id.clone());
            map.insert(pg.id.clone(), BoundSymbol::Postgres { first_db });
        }
        TopItem::Valkey(valkey) => {
            map.insert(valkey.id.clone(), BoundSymbol::Valkey);
        }
        TopItem::S3(s3) => {
            map.insert(
                s3.bucket.clone(),
                BoundSymbol::S3 {
                    bucket: s3.bucket.clone(),
                    policy: s3.policy_at(features.active()),
                },
            );
            collect_s3_cdns(&s3.body.items, &s3.bucket, map);
        }
        TopItem::Image(image) => bind_image_services(&image.body.items, features, map),
        TopItem::On(on) => on.for_each_branch(&mut |body| match body {
            OnBody::Inline(inner) => collect_symbols(inner, features, saw_domain, map),
            OnBody::Block(block) => {
                for inner in &block.items {
                    collect_symbols(inner, features, saw_domain, map);
                }
            }
        }),
        _ => {}
    }
}

/// Binds every `service` of one image, matching the checker's flat, branch-agnostic namespace.
///
/// A service exists regardless of which `on` branch declares it, so `arg` evaluation is total for
/// a checked document; its port, by contrast, is the last one an **active** branch declares.
fn bind_image_services(
    items: &[ImageItem],
    features: &FeatureSet,
    map: &mut BTreeMap<String, BoundSymbol>,
) {
    for item in items {
        match item {
            ImageItem::Service(service) => {
                map.insert(
                    service.id.clone(),
                    BoundSymbol::Service {
                        name: service.id.clone(),
                        port: active_port(&service.body.items, features),
                    },
                );
            }
            ImageItem::On(on) => on.for_each_branch(&mut |branch| match branch {
                OnBody::Inline(inner) => {
                    bind_image_services(std::slice::from_ref(inner.as_ref()), features, map);
                }
                OnBody::Block(block) => bind_image_services(&block.items, features, map),
            }),
            _ => {}
        }
    }
}

/// The last `port <u16>` an active branch of a service body declares, in declaration order.
fn active_port(items: &[ServiceItem], features: &FeatureSet) -> Option<u16> {
    let mut port = None;
    for item in items {
        match item {
            ServiceItem::Port(value) => port = Some(*value),
            ServiceItem::On(on) => {
                if let Some(body) = active(on, features) {
                    let found = match body {
                        ActiveBody::Inline(inner) => {
                            active_port(std::slice::from_ref(inner), features)
                        }
                        ActiveBody::Block(block) => active_port(&block.items, features),
                    };
                    if found.is_some() {
                        port = found;
                    }
                }
            }
            _ => {}
        }
    }
    port
}

fn collect_pg_dbs(items: &[PostgresItem], out: &mut Vec<String>) {
    for item in items {
        match item {
            PostgresItem::Database(db) => out.push(db.id.clone()),
            PostgresItem::On(on) => on.for_each_branch(&mut |body| match body {
                OnBody::Inline(inner) => collect_pg_dbs(std::slice::from_ref(inner.as_ref()), out),
                OnBody::Block(block) => collect_pg_dbs(&block.items, out),
            }),
            _ => {}
        }
    }
}

fn collect_s3_cdns(items: &[S3Item], bucket: &str, map: &mut BTreeMap<String, BoundSymbol>) {
    for item in items {
        match item {
            S3Item::Cdn(cdn) => {
                map.insert(
                    cdn.id.clone(),
                    BoundSymbol::Cdn {
                        bucket: bucket.to_owned(),
                    },
                );
            }
            S3Item::On(on) => on.for_each_branch(&mut |body| match body {
                OnBody::Inline(inner) => {
                    collect_s3_cdns(std::slice::from_ref(inner.as_ref()), bucket, map);
                }
                OnBody::Block(block) => collect_s3_cdns(&block.items, bucket, map),
            }),
            S3Item::Policy(_) => {}
        }
    }
}
