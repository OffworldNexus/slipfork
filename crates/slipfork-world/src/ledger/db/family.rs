//! Root-family delete: one transaction removes a root row and every fork beneath it.
//!
//! This is the only delete path that accepts a root row. `drop` (for a root whose checkout is
//! gone), `up` (for a dead row whose family holds no data), and `down` (only when every store of
//! the family is wholly absent) reach it. The store, pod, and
//! data cleanup happens in the daemon before this runs, so a failure there leaves every row.

use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};

use super::super::error::{LedgerError, LedgerResult};
use super::{StateDb, forks, worlds};

impl StateDb {
    /// Deletes the root row `root_id` and every fork beneath it in one transaction.
    ///
    /// Each fork is re-parented onto the root first, so no `parent_id` edge can block a delete
    /// and the fork rows go in any order; a fork's `worlds` row cascades its own edge.
    pub(crate) fn retire_family(&self, root_id: i64) -> LedgerResult<()> {
        let conn = self.writer_conn()?;
        self.run(async {
            let tx = conn.begin().await.map_err(LedgerError::db)?;
            let family = forks::Entity::find()
                .filter(forks::Column::RootId.eq(root_id))
                .all(&tx)
                .await
                .map_err(LedgerError::db)?;
            forks::Entity::update_many()
                .col_expr(forks::Column::ParentId, Expr::value(root_id))
                .filter(forks::Column::RootId.eq(root_id))
                .exec(&tx)
                .await
                .map_err(LedgerError::db)?;
            for fork in family {
                worlds::Entity::delete_by_id(fork.world_id)
                    .exec(&tx)
                    .await
                    .map_err(LedgerError::db)?;
            }
            worlds::Entity::delete_by_id(root_id)
                .exec(&tx)
                .await
                .map_err(LedgerError::db)?;
            tx.commit().await.map_err(LedgerError::db)?;
            Ok(())
        })
    }
}
