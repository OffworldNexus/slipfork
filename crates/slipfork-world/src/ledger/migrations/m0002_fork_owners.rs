//! `forks` gains the frozen owner record of `specs/03` §7.7: the `CODEOWNERS` path and text, the
//! identities, and the baseline. Existing forks read back an empty record.

use sea_orm_migration::prelude::*;

use crate::ledger::entity::forks;

/// Adds the owner columns to `forks`, one `ALTER TABLE` each, as SQLite requires. A column that is
/// already present is left alone, so a re-run after the version table was lost cannot fail.
#[derive(DeriveMigrationName)]
pub struct M0002ForkOwners;

impl MigrationTrait for M0002ForkOwners {
    fn up<'life0, 'life1, 'async_trait>(
        &'life0 self,
        manager: &'life1 SchemaManager<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), DbErr>> + Send + 'async_trait>>
    where
        Self: 'async_trait,
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        Box::pin(async move {
            let columns = [
                (
                    "owners_path",
                    ColumnDef::new(forks::Column::OwnersPath)
                        .string()
                        .to_owned(),
                ),
                (
                    "owners_text",
                    ColumnDef::new(forks::Column::OwnersText)
                        .string()
                        .to_owned(),
                ),
                (
                    "identities",
                    ColumnDef::new(forks::Column::Identities)
                        .string()
                        .not_null()
                        .default("[]")
                        .to_owned(),
                ),
                (
                    "owners_baseline",
                    ColumnDef::new(forks::Column::OwnersBaseline)
                        .string()
                        .to_owned(),
                ),
            ];
            for (name, column) in columns {
                if manager.has_column("forks", name).await? {
                    continue;
                }
                manager
                    .alter_table(
                        Table::alter()
                            .table(forks::Entity)
                            .add_column(column)
                            .to_owned(),
                    )
                    .await?;
            }
            Ok(())
        })
    }
}
