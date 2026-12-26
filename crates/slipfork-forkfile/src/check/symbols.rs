//! The flat, globally unique `Forkfile` symbol namespace and its collectors.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::*;
use crate::diag::{Diagnostic, Diagnostics};
use crate::span::Span;

/// The kind of declaration a symbol names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    /// `postgres <id>`
    Postgres,
    /// `database <id>` inside a postgres block.
    Database,
    /// `valkey <id>`
    Valkey,
    /// `s3 <bucket>`
    S3,
    /// `cdn <id>` inside an s3 block.
    Cdn,
    /// `domain <id>`
    Domain,
    /// `image <id>`
    Image,
    /// `service <id>`
    Service,
}

impl SymbolKind {
    /// The keyword this symbol was declared with.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Database => "database",
            Self::Valkey => "valkey",
            Self::S3 => "s3",
            Self::Cdn => "cdn",
            Self::Domain => "domain",
            Self::Image => "image",
            Self::Service => "service",
        }
    }

    /// Typed properties exposed by this symbol, if any.
    #[must_use]
    pub const fn properties(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Postgres | Self::Database => {
                Some(&["url", "host", "port", "name", "user", "password"])
            }
            Self::Valkey => Some(&["url", "host", "port"]),
            Self::S3 => Some(&["url", "endpoint", "bucket", "access_key", "secret_key"]),
            Self::Cdn => Some(&["domain", "url"]),
            Self::Domain => Some(&["name"]),
            Self::Service => Some(&["private_host", "port", "private_url", "name"]),
            Self::Image => None,
        }
    }

    /// Whether `property` exists only while the world runs, so a build-time `arg` can never read it.
    #[must_use]
    pub fn is_runtime_address(self, property: &str) -> bool {
        self == Self::Service && matches!(property, "private_host" | "private_url")
    }

    /// Whether reading `property` needs the symbol's unconditional `port`.
    #[must_use]
    pub fn needs_unconditional_port(self, property: &str) -> bool {
        self == Self::Service && matches!(property, "private_host" | "port" | "private_url")
    }

    /// The retired spelling `property` was renamed to, if any: `web.url` is now `web.private_url`
    /// and `web.host` is now `web.private_host`. Reading a retired name is refused with the new one.
    #[must_use]
    pub fn renamed_property(self, property: &str) -> Option<&'static str> {
        match (self, property) {
            (Self::Service, "url") => Some("private_url"),
            (Self::Service, "host") => Some("private_host"),
            _ => None,
        }
    }

    /// The typed value type of a property on this symbol.
    #[must_use]
    pub fn property_type(self, property: &str) -> Option<&'static str> {
        match (self, property) {
            (Self::Postgres | Self::Database | Self::Valkey, "port") => Some("number"),
            (Self::Service, "port") => Some("number"),
            (Self::Postgres | Self::Database, "url" | "host" | "name" | "user" | "password")
            | (Self::Valkey, "url" | "host")
            | (Self::S3, "url" | "endpoint" | "bucket" | "access_key" | "secret_key")
            | (Self::Cdn, "domain" | "url")
            | (Self::Domain | Self::Service, "name")
            | (Self::Service, "private_host" | "private_url") => Some("string"),
            _ => None,
        }
    }
}

/// One declaration in the flat namespace.
#[derive(Debug, Clone)]
pub struct Symbol {
    /// What kind of declaration this is.
    pub kind: SymbolKind,
    /// The declared `s3` bucket policy; `Private` for every other kind.
    pub policy: BucketPolicy,
    /// The `port <u16>` a service declares directly in its body; `None` when it has none.
    ///
    /// `on` branches never count: only an unconditional port exists under every feature set.
    pub port: Option<u16>,
    /// Where the id was declared.
    pub span: Span,
}

/// The flat, globally unique symbol table for one document.
#[derive(Debug, Clone, Default)]
pub struct SymbolTable {
    entries: BTreeMap<String, Symbol>,
}

impl SymbolTable {
    /// Declares `name`, returning the duplicate diagnostic when it is taken.
    pub fn declare(&mut self, name: &str, kind: SymbolKind, span: Span) -> Result<(), Diagnostic> {
        if name == "self" {
            return Err(Diagnostic::new(
                span,
                "`self` is reserved for the app's own `url`, `domain`, and `scheme`",
                "rename the declaration; write `self.url`, `self.domain`, or `self.scheme` instead",
            ));
        }
        if let Some(existing) = self.entries.get(name) {
            let first = existing.span;
            return Err(Diagnostic::new(
                span,
                format!(
                    "duplicate symbol `{name}` declared as `{}` at Forkfile:{}:{} and `{}` here",
                    existing.kind.label(),
                    first.line(),
                    first.col(),
                    kind.label()
                ),
                "rename one declaration so every `postgres`, `database`, `valkey`, `s3`, `cdn`, `domain`, `image`, and `service` id stays globally unique",
            ));
        }
        self.entries.insert(
            name.to_string(),
            Symbol {
                kind,
                policy: BucketPolicy::Private,
                port: None,
                span,
            },
        );
        Ok(())
    }

    /// Looks up a symbol by id.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Symbol> {
        self.entries.get(name)
    }

    /// Whether `name` is declared.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// The number of declared symbols.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no symbols are declared.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates symbols in id order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Symbol)> + '_ {
        self.entries
            .iter()
            .map(|(name, symbol)| (name.as_str(), symbol))
    }

    /// Collects every declaration in source order, recording duplicates.
    pub(crate) fn from_document(document: &Forkfile, diagnostics: &mut Diagnostics) -> Self {
        let mut table = Self::default();
        for item in &document.items.items {
            table.collect_top(item, diagnostics);
        }
        table
    }

    fn record(&mut self, diagnostics: &mut Diagnostics, name: &str, kind: SymbolKind, span: Span) {
        if let Err(diagnostic) = self.declare(name, kind, span) {
            diagnostics.push(diagnostic);
        }
    }

    fn collect_top(&mut self, item: &TopItem, diagnostics: &mut Diagnostics) {
        match item {
            TopItem::Features(_) | TopItem::Env(_) => {}
            TopItem::Image(image) => {
                self.record(diagnostics, &image.id, SymbolKind::Image, image.id_span);
                for item in &image.body.items {
                    self.collect_image_item(item, diagnostics, &image.id);
                }
            }
            TopItem::On(on) => on.for_each_branch(&mut |body| match body {
                OnBody::Inline(inner) => self.collect_top(inner, diagnostics),
                OnBody::Block(block) => {
                    for item in &block.items {
                        self.collect_top(item, diagnostics);
                    }
                }
            }),
            TopItem::Domain(domain) => {
                self.record(diagnostics, &domain.id, SymbolKind::Domain, domain.id_span);
            }
            TopItem::Postgres(postgres) => {
                self.record(
                    diagnostics,
                    &postgres.id,
                    SymbolKind::Postgres,
                    postgres.id_span,
                );
                self.collect_postgres_items(&postgres.body.items, diagnostics);
            }
            TopItem::Valkey(valkey) => {
                self.record(diagnostics, &valkey.id, SymbolKind::Valkey, valkey.id_span);
            }
            TopItem::S3(s3) => {
                self.record(diagnostics, &s3.bucket, SymbolKind::S3, s3.id_span);
                if let Some(symbol) = self.entries.get_mut(&s3.bucket) {
                    symbol.policy = s3.policy_at(&BTreeSet::new());
                }
                self.collect_s3_items(&s3.body.items, diagnostics);
            }
        }
    }

    fn collect_image_item(&mut self, item: &ImageItem, diagnostics: &mut Diagnostics, owner: &str) {
        match item {
            ImageItem::Service(service) => {
                let port = Self::last_port(&service.body.items);
                // A service may reuse its enclosing image's slot (`image x { service x }`): that
                // slot becomes the service's, so `x.port` resolves like any other service's.
                if service.id == owner {
                    if let Some(symbol) = self.entries.get_mut(&service.id) {
                        symbol.kind = SymbolKind::Service;
                        symbol.port = port;
                    }
                } else {
                    self.record(
                        diagnostics,
                        &service.id,
                        SymbolKind::Service,
                        service.id_span,
                    );
                    if let Some(symbol) = self.entries.get_mut(&service.id)
                        && symbol.kind == SymbolKind::Service
                    {
                        symbol.port = port;
                    }
                }
            }
            ImageItem::On(on) => on.for_each_branch(&mut |body| match body {
                OnBody::Inline(inner) => self.collect_image_item(inner, diagnostics, owner),
                OnBody::Block(block) => {
                    for item in &block.items {
                        self.collect_image_item(item, diagnostics, owner);
                    }
                }
            }),
            _ => {}
        }
    }

    /// The last unconditional `port <u16>` declared directly in a service body.
    ///
    /// An `on`-branch port is deliberately ignored: it is absent under other feature sets, so it
    /// can never satisfy a symbol every checked `arg` must be able to read.
    fn last_port(items: &[ServiceItem]) -> Option<u16> {
        let mut port = None;
        for item in items {
            if let ServiceItem::Port(value) = item {
                port = Some(*value);
            }
        }
        port
    }

    fn collect_postgres_items(&mut self, items: &[PostgresItem], diagnostics: &mut Diagnostics) {
        for item in items {
            match item {
                PostgresItem::Database(database) => {
                    self.record(
                        diagnostics,
                        &database.id,
                        SymbolKind::Database,
                        database.id_span,
                    );
                }
                PostgresItem::On(on) => on.for_each_branch(&mut |body| match body {
                    OnBody::Inline(inner) => {
                        self.collect_postgres_items(
                            std::slice::from_ref(inner.as_ref()),
                            diagnostics,
                        );
                    }
                    OnBody::Block(block) => {
                        self.collect_postgres_items(&block.items, diagnostics);
                    }
                }),
                PostgresItem::Version(_) => {}
            }
        }
    }

    fn collect_s3_items(&mut self, items: &[S3Item], diagnostics: &mut Diagnostics) {
        for item in items {
            match item {
                S3Item::Cdn(cdn) => {
                    self.record(diagnostics, &cdn.id, SymbolKind::Cdn, cdn.id_span);
                }
                S3Item::On(on) => on.for_each_branch(&mut |body| match body {
                    OnBody::Inline(inner) => {
                        self.collect_s3_items(std::slice::from_ref(inner.as_ref()), diagnostics);
                    }
                    OnBody::Block(block) => self.collect_s3_items(&block.items, diagnostics),
                }),
                S3Item::Policy(_) => {}
            }
        }
    }
}
