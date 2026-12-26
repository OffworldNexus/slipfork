//! Moved-checkout adoption: rewrite one row's path (and its `.forks/*` descendants) in place.
//!
//! The id, `store_root`, lease, world data, and fork edges are untouched, so a moved checkout
//! keeps serving its original store and family instead of becoming a second identity.

use std::path::Path;

use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, EntityTrait, QueryFilter, TransactionTrait,
};

use super::super::entity::WorldState;
use super::super::error::{LedgerError, LedgerResult};
use super::{StateDb, unique_or_db, worlds};

impl StateDb {
    /// Rewrites the row `id` to `new_checkout`, carrying every `<old>/.forks/<name>` descendant.
    ///
    /// A `broken` row settles at `stopped` with its problem cleared: the path divergence is
    /// exactly what adoption repairs. A missing row or a path already held by another row fails
    /// closed.
    pub(crate) fn adopt_checkout(
        &self,
        id: i64,
        new_checkout: &Path,
        now_ms: i64,
    ) -> LedgerResult<worlds::Model> {
        let conn = self.writer_conn()?;
        let new_checkout = new_checkout.to_string_lossy().into_owned();
        self.run(async move {
            let tx = conn.begin().await.map_err(LedgerError::db)?;
            let model = worlds::Entity::find_by_id(id)
                .one(&tx)
                .await
                .map_err(LedgerError::db)?
                .ok_or(LedgerError::UnknownRow { id })?;
            let prefix = format!("{}/.forks/", model.checkout_path.trim_end_matches('/'));
            let rows = worlds::Entity::find()
                .all(&tx)
                .await
                .map_err(LedgerError::db)?;
            let mut adopted = None;
            for row in rows {
                let target = if row.id == id {
                    Some(new_checkout.clone())
                } else {
                    row.checkout_path
                        .strip_prefix(&prefix)
                        .map(|rest| format!("{new_checkout}/.forks/{rest}"))
                };
                let Some(target) = target else {
                    continue;
                };
                let is_adopted = row.id == id;
                let was_broken = row.state == WorldState::Broken;
                let mut patch: worlds::ActiveModel = row.into();
                patch.checkout_path = ActiveValue::Set(target);
                patch.updated_at_ms = ActiveValue::Set(now_ms);
                if is_adopted && was_broken {
                    patch.state = ActiveValue::Set(WorldState::Stopped);
                    patch.problem = ActiveValue::Set(None);
                }
                let updated = patch.update(&tx).await.map_err(unique_or_db)?;
                if updated.id == id {
                    adopted = Some(updated);
                }
            }
            tx.commit().await.map_err(LedgerError::db)?;
            adopted.ok_or(LedgerError::UnknownRow { id })
        })
    }

    /// Points every row in `ids` at `store_root` in one statement: the re-home of a stuck family.
    pub(crate) fn rehome_stores(
        &self,
        ids: &[i64],
        store_root: &Path,
        now_ms: i64,
    ) -> LedgerResult<()> {
        let conn = self.writer_conn()?;
        let store_root = store_root.to_string_lossy().into_owned();
        let ids = ids.to_vec();
        self.run(async {
            worlds::Entity::update_many()
                .col_expr(worlds::Column::StoreRoot, Expr::value(store_root))
                .col_expr(worlds::Column::UpdatedAtMs, Expr::value(now_ms))
                .filter(worlds::Column::Id.is_in(ids))
                .exec(conn)
                .await
                .map_err(super::support::unique_or_db)?;
            Ok(())
        })
    }
}
