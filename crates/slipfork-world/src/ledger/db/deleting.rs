//! Fork deletion writes: the `deleting` mark that precedes every snapshot destroy, and the row delete
//! that ends it. The daemon runs these under its core lock, so no other verb interleaves with them.

use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};

use super::StateDb;
use crate::ledger::entity::{forks, worlds};
use crate::ledger::{LedgerError, LedgerResult, WorldPatch, WorldState};

impl StateDb {
    /// The check and the set run under the daemon's core lock, so no other verb interleaves.
    /// Applies `patch` to a fork row that may start `deleting`: a root row is refused, and only a
    /// settled fork (`stopped`, `broken`, or already `deleting`) may move. Re-entrant, so a resumed
    /// `drop` or `gc` marks the same row again.
    pub(crate) fn mark_fork_deleting(
        &self,
        id: i64,
        patch: WorldPatch,
        now_ms: i64,
    ) -> LedgerResult<()> {
        let conn = self.writer_conn()?;
        let (world, fork): (Option<worlds::Model>, Option<forks::Model>) = self.run(async {
            let world = worlds::Entity::find_by_id(id)
                .one(conn)
                .await
                .map_err(LedgerError::db)?;
            let fork = forks::Entity::find_by_id(id)
                .one(conn)
                .await
                .map_err(LedgerError::db)?;
            Ok::<_, LedgerError>((world, fork))
        })?;
        let Some(world) = world else {
            return Err(LedgerError::UnknownRow { id });
        };
        if fork.is_none() {
            return Err(LedgerError::RootRow {
                world_name: world.world_name,
            });
        }
        match world.state {
            WorldState::Stopped | WorldState::Broken | WorldState::Deleting => {}
            other => {
                return Err(LedgerError::Invalid {
                    message: format!(
                        "fork `{}` is {}, so it cannot be deleted yet\nnext: run `slipfork down {}`",
                        world.world_name,
                        other.as_str(),
                        world.world_name
                    ),
                });
            }
        }
        self.set_state(id, patch, now_ms)
    }

    /// The single delete path: splice children, then delete the `worlds` row (fork cascades).
    pub(crate) fn delete_fork_row(&self, id: i64) -> LedgerResult<()> {
        let conn = self.writer_conn()?;
        self.run(async {
            let tx = conn.begin().await.map_err(LedgerError::db)?;
            let Some(fork) = forks::Entity::find_by_id(id)
                .one(&tx)
                .await
                .map_err(LedgerError::db)?
            else {
                let world = worlds::Entity::find_by_id(id)
                    .one(&tx)
                    .await
                    .map_err(LedgerError::db)?;
                tx.rollback().await.map_err(LedgerError::db)?;
                return match world {
                    Some(world) => Err(LedgerError::RootRow {
                        world_name: world.world_name,
                    }),
                    None => Err(LedgerError::UnknownRow { id }),
                };
            };
            forks::Entity::update_many()
                .col_expr(forks::Column::ParentId, Expr::value(fork.parent_id))
                .filter(forks::Column::ParentId.eq(id))
                .exec(&tx)
                .await
                .map_err(LedgerError::db)?;
            worlds::Entity::delete_by_id(id)
                .exec(&tx)
                .await
                .map_err(LedgerError::db)?;
            tx.commit().await.map_err(LedgerError::db)?;
            Ok(())
        })
    }
}
