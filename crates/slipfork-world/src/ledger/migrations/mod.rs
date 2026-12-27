//! Forward-only ledger migrations (`specs/03` §7.2): `up` only, never auto-wipe.

pub mod m0001_create_ledger;
pub mod m0002_fork_owners;

use sea_orm_migration::prelude::*;

pub use m0001_create_ledger::M0001CreateLedger;
pub use m0002_fork_owners::M0002ForkOwners;

/// The shipped migration sequence.
pub struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(M0001CreateLedger), Box::new(M0002ForkOwners)]
    }
}
