//! The live rows a daemon `log` or `step` frame may belong to.

use serde_json::Value;

use super::LiveKey;

/// The live rows one frame may belong to, most specific first: its `image`/`index` step, then its
/// boot row (`kind`/`name`, or the kind its `label` starts with).
pub(super) fn keys_for(event: &Value) -> Vec<LiveKey> {
    let mut keys = Vec::new();
    if let (Some(image), Some(index)) = (event["image"].as_str(), event["index"].as_u64()) {
        keys.push(LiveKey::Step {
            image: image.to_owned(),
            index: usize::try_from(index).unwrap_or(0),
        });
    }
    if let Some(name) = event["name"].as_str() {
        if let Some(kind) = event["kind"].as_str() {
            keys.push(LiveKey::Boot {
                kind: kind.to_owned(),
                name: name.to_owned(),
            });
        } else if let Some((kind, _)) = event["label"].as_str().and_then(|l| l.split_once(' ')) {
            keys.push(LiveKey::Boot {
                kind: kind.to_owned(),
                name: name.to_owned(),
            });
        }
    }
    keys
}
