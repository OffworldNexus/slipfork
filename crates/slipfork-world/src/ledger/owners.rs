//! The frozen owner record a fork keeps (`specs/03` §7.7): its types, and the decoding and encoding
//! of the stored columns. The ledger keeps plain values here; nothing in this file reads a file.

use serde::{Deserialize, Serialize};

use super::entity;
use super::{LedgerError, LedgerResult};

/// Encodes a fork's identities and baseline as the JSON text its columns store. A value that cannot
/// be encoded is refused, never stored as an empty one.
pub(super) fn encode(name: &str, record: &OwnersRecord) -> LedgerResult<(String, Option<String>)> {
    let identities =
        serde_json::to_string(&record.identities).map_err(|error| encode_error(name, &error))?;
    let baseline = record
        .baseline
        .as_ref()
        .map(|baseline| serde_json::to_string(baseline).map_err(|error| encode_error(name, &error)))
        .transpose()?;
    Ok((identities, baseline))
}

fn encode_error(name: &str, error: &serde_json::Error) -> LedgerError {
    LedgerError::Invalid {
        message: format!(
            "cannot store the owner record of fork `{name}`: {error}\nnext: report this as a bug"
        ),
    }
}
/// The owner record a fork freezes when it is created (`specs/03` §7.7). Written once, in the same
/// transaction as the fork's row; nothing updates it afterwards.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnersRecord {
    /// The `CODEOWNERS` path, relative to the work-tree root; `None` when the project has none.
    pub path: Option<String>,
    /// The `CODEOWNERS` text as it was read at creation.
    pub text: Option<String>,
    /// The identities `--as` gave the fork, lower-cased, in the order they were given.
    pub identities: Vec<String>,
    /// The baseline: the fork's first commit and each owned file already changed.
    pub baseline: Option<OwnersBaseline>,
}

/// The baseline frozen with a fork: its first commit, and the owned files already changed then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnersBaseline {
    /// The HEAD commit of the fork checkout when it was created; `None` when it had no state of its own.
    pub head: Option<String>,
    /// Each owned path already changed, with its blob id (`None` when the file was removed).
    pub files: Vec<BaselineFile>,
}

/// One owned file that was already changed when its fork was created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineFile {
    /// The path relative to the work-tree root.
    pub path: String,
    /// The blob id of the working-tree file; `None` when it was gone.
    pub blob: Option<String>,
}

/// One fork's frozen owner record as the ledger reads it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkOwners {
    /// `worlds.id` of the fork.
    pub world_id: i64,
    /// The identities the fork froze, in the order they were given.
    pub identities: Vec<String>,
    /// The frozen `CODEOWNERS` path, if the parent had one.
    pub path: Option<String>,
    /// The frozen `CODEOWNERS` text, if the parent had one.
    pub text: Option<String>,
    /// The frozen baseline, if the parent had a `CODEOWNERS` file.
    pub baseline: Option<OwnersBaseline>,
}

/// Decodes one stored fork row's owner columns; a malformed value fails closed.
pub(super) fn owners_row(model: entity::forks::Model) -> LedgerResult<ForkOwners> {
    let identities: Vec<String> = serde_json::from_str(&model.identities)
        .map_err(|error| frozen_error(&model.name, &error))?;
    let baseline: Option<OwnersBaseline> = match &model.owners_baseline {
        Some(text) => {
            Some(serde_json::from_str(text).map_err(|error| frozen_error(&model.name, &error))?)
        }
        None => None,
    };
    Ok(ForkOwners {
        world_id: model.world_id,
        identities,
        path: model.owners_path,
        text: model.owners_text,
        baseline,
    })
}

fn frozen_error(name: &str, error: &serde_json::Error) -> LedgerError {
    LedgerError::Invalid {
        message: format!(
            "the owner record of fork `{name}` is unreadable: {error}\nnext: report this as a bug"
        ),
    }
}
