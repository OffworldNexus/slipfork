//! Projecting one `ps` world into the domain-first rows the tree renders.
//!
//! Every routed row is the same shape — `<path> -> <target>`, an optional kind tag, and one
//! lifecycle word — so an S3 bucket is just a `/` row on its own `<bucket>.<world>.localhost`
//! domain. Services, resources, and orphaned pods without a route land in `support`.

use crate::ps::{PsBucketPolicy, PsKind, PsService, PsWorld, PsWorldState};
use crate::ui::report::{Done, Outcome};
use slipfork_ingress::{route_authorities, route_host};
use slipfork_world::ResourceKind;

/// One domain authority and the sub-paths mapped onto it.
#[derive(Debug, Clone)]
pub struct DomainRows {
    /// Host without the `http://` scheme (`demo.localhost`).
    pub host: String,
    /// Routed sub-paths in declaration order.
    pub rows: Vec<RoutedRow>,
}

/// One `<path> -> <target>` row under a domain.
#[derive(Debug, Clone)]
pub struct RoutedRow {
    /// Leading path prefix.
    pub path: String,
    /// Service or bucket the path maps to.
    pub target: String,
    /// `s3 (private)`/`s3 (public-read)` tag, when the target is not a service.
    pub kind: Option<String>,
    /// Lifecycle word.
    pub state: Outcome,
}

/// One unrouted service, resource, or orphaned pod.
#[derive(Debug, Clone)]
pub struct SupportRow {
    /// Step keyword: `service`, `postgres 18`, or `valkey 7`.
    pub keyword: String,
    /// Service or resource id.
    pub target: String,
    /// Lifecycle word.
    pub state: Outcome,
    /// Declared `run:` command, printed plain in the final column when known.
    pub command: Option<String>,
    /// Child `database` names printed in grey under a postgres row, in declared order.
    pub databases: Vec<String>,
}

/// One world's domains and support group.
#[derive(Debug, Clone)]
pub struct WorldRows<'a> {
    /// The world or fork this projection came from.
    pub world: &'a PsWorld,
    /// Routed domains in declaration order.
    pub domains: Vec<DomainRows>,
    /// Unrouted rows, always rendered last.
    pub support: Vec<SupportRow>,
}

/// Projects every declared service, bucket, and resource of one world.
#[must_use]
pub fn project(world: &PsWorld) -> WorldRows<'_> {
    let primary = world
        .url
        .strip_prefix("http://")
        .unwrap_or(&world.url)
        .to_owned();
    let mut domains: Vec<DomainRows> = Vec::new();
    let mut support = Vec::new();
    for service in &world.services {
        // A stopped world prints only its declared postgres resources, each as `stopped`.
        if world.state == PsWorldState::Stopped && service.kind != PsKind::Postgres {
            continue;
        }
        let state = if world.state == PsWorldState::Stopped {
            Outcome::Stopped
        } else {
            state(service, world.booting)
        };
        if service.kind == PsKind::S3 {
            let host = route_host(&primary, Some(service.id.as_str()));
            let row = RoutedRow {
                path: "/".to_owned(),
                target: service.id.clone(),
                kind: Some(descriptor(service)),
                state,
            };
            push_row(&mut domains, host, row);
        } else if !service.routes.is_empty() {
            for route in &service.routes {
                let authority =
                    route_authorities(world.primary_domain.as_deref(), route.domain.as_deref());
                let host = route_host(&primary, authority.as_deref());
                let row = RoutedRow {
                    path: route.prefix.clone(),
                    target: service.id.clone(),
                    kind: None,
                    state,
                };
                push_row(&mut domains, host, row);
            }
        } else {
            support.push(SupportRow {
                keyword: descriptor(service),
                target: service.id.clone(),
                state,
                command: service.command.clone(),
                databases: service.databases.clone(),
            });
        }
    }
    WorldRows {
        world,
        domains,
        support,
    }
}

fn push_row(domains: &mut Vec<DomainRows>, host: String, row: RoutedRow) {
    match domains.iter_mut().find(|domain| domain.host == host) {
        Some(domain) => domain.rows.push(row),
        None => domains.push(DomainRows {
            host,
            rows: vec![row],
        }),
    }
}

fn state(service: &PsService, booting: bool) -> Outcome {
    if booting {
        Outcome::Ok(Done::Starting)
    } else if !service.running {
        Outcome::Failed { at: None }
    } else if service.orphaned {
        Outcome::Orphaned
    } else {
        Outcome::Ok(Done::Running)
    }
}

/// The version a resource row shows: the declared one, else the owner's pinned default.
fn resource_version(service: &PsService, kind: ResourceKind) -> &str {
    service
        .version
        .as_deref()
        .or(kind.default_version())
        .unwrap_or_default()
}

fn descriptor(service: &PsService) -> String {
    match service.kind {
        PsKind::Postgres => format!(
            "postgres {}",
            resource_version(service, ResourceKind::Postgres)
        ),
        PsKind::Valkey => format!("valkey {}", resource_version(service, ResourceKind::Valkey)),
        PsKind::S3 if service.policy == Some(PsBucketPolicy::PublicRead) => {
            "s3 (public-read)".to_owned()
        }
        PsKind::S3 => "s3 (private)".to_owned(),
        PsKind::Cdn => "cdn".to_owned(),
        PsKind::Image => "image".to_owned(),
        PsKind::Service => "service".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::state;
    use crate::ps::{PsKind, PsService};
    use crate::ui::report::{Done, Outcome};

    fn service() -> PsService {
        PsService {
            id: "api".to_owned(),
            kind: PsKind::Service,
            running: true,
            port: Some(8000),
            version: None,
            cdn: None,
            policy: None,
            pid: None,
            routes: Vec::new(),
            orphaned: false,
            image: None,
            command: None,
            databases: Vec::new(),
            started_at_ms: None,
            folder: None,
            workdir: None,
            url: None,
            changed_since_start: None,
            config_changed_since_up: None,
        }
    }

    #[test]
    fn a_booting_service_projects_the_typed_starting_state() {
        assert_eq!(state(&service(), true), Outcome::Ok(Done::Starting));
        assert_eq!(Outcome::Ok(Done::Starting).plain(), "starting");
    }
}
