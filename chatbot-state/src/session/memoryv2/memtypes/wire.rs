use serde::{Deserialize, Serialize};

use super::patch::{PatchArtifact, PatchDecision, PatchItem, PatchOpenItem};
use super::state::{ArtifactItem, DecisionItem, Item, OpenItem};
use super::{nullable, nullable_elements};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionWire {
    #[serde(default, deserialize_with = "nullable")]
    id: String,
    #[serde(default, deserialize_with = "nullable")]
    text: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    priority: String,
    #[serde(default, deserialize_with = "nullable")]
    last_touched_turn_id: i64,
    #[serde(default, deserialize_with = "nullable_elements")]
    evidence_turn_ids: Vec<i64>,
    #[serde(default, deserialize_with = "nullable")]
    topic: String,
    #[serde(default, deserialize_with = "nullable")]
    decision: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenWire {
    #[serde(default, deserialize_with = "nullable")]
    id: String,
    #[serde(default, deserialize_with = "nullable")]
    text: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    priority: String,
    #[serde(default, deserialize_with = "nullable")]
    last_touched_turn_id: i64,
    #[serde(default, deserialize_with = "nullable_elements")]
    evidence_turn_ids: Vec<i64>,
    #[serde(default, deserialize_with = "nullable")]
    owner: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactWire {
    #[serde(default, deserialize_with = "nullable")]
    id: String,
    #[serde(default, deserialize_with = "nullable")]
    text: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    priority: String,
    #[serde(default, deserialize_with = "nullable")]
    last_touched_turn_id: i64,
    #[serde(default, deserialize_with = "nullable_elements")]
    evidence_turn_ids: Vec<i64>,
    #[serde(default, deserialize_with = "nullable")]
    name: String,
    #[serde(default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default, deserialize_with = "nullable")]
    value: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct PatchDecisionWire {
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    text: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    priority: String,
    #[serde(default, deserialize_with = "nullable_elements")]
    evidence_turn_ids: Vec<i64>,
    #[serde(default, deserialize_with = "nullable")]
    topic: String,
    #[serde(default, deserialize_with = "nullable")]
    decision: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct PatchOpenWire {
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    text: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    priority: String,
    #[serde(default, deserialize_with = "nullable_elements")]
    evidence_turn_ids: Vec<i64>,
    #[serde(default, deserialize_with = "nullable")]
    owner: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct PatchArtifactWire {
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    text: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    priority: String,
    #[serde(default, deserialize_with = "nullable_elements")]
    evidence_turn_ids: Vec<i64>,
    #[serde(default, deserialize_with = "nullable")]
    name: String,
    #[serde(default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default, deserialize_with = "nullable")]
    value: String,
}

const fn item(id: String, text: String, status: String, priority: String) -> Item {
    Item {
        id,
        text,
        status,
        priority,
        last_touched_turn_id: 0,
        evidence_turn_ids: Vec::new(),
    }
}

const fn patch_item(
    target_id: Option<String>,
    text: String,
    status: String,
    priority: String,
) -> PatchItem {
    PatchItem {
        target_id,
        text,
        status,
        priority,
        evidence_turn_ids: Vec::new(),
    }
}

impl From<DecisionWire> for DecisionItem {
    fn from(wire: DecisionWire) -> Self {
        let mut item = item(wire.id, wire.text, wire.status, wire.priority);
        item.last_touched_turn_id = wire.last_touched_turn_id;
        item.evidence_turn_ids = wire.evidence_turn_ids;
        Self {
            item,
            topic: wire.topic,
            decision: wire.decision,
        }
    }
}

impl From<DecisionItem> for DecisionWire {
    fn from(value: DecisionItem) -> Self {
        let item = value.item;
        Self {
            id: item.id,
            text: item.text,
            status: item.status,
            priority: item.priority,
            last_touched_turn_id: item.last_touched_turn_id,
            evidence_turn_ids: item.evidence_turn_ids,
            topic: value.topic,
            decision: value.decision,
        }
    }
}

impl From<OpenWire> for OpenItem {
    fn from(wire: OpenWire) -> Self {
        let mut item = item(wire.id, wire.text, wire.status, wire.priority);
        item.last_touched_turn_id = wire.last_touched_turn_id;
        item.evidence_turn_ids = wire.evidence_turn_ids;
        Self {
            item,
            owner: wire.owner,
        }
    }
}

impl From<OpenItem> for OpenWire {
    fn from(value: OpenItem) -> Self {
        let item = value.item;
        Self {
            id: item.id,
            text: item.text,
            status: item.status,
            priority: item.priority,
            last_touched_turn_id: item.last_touched_turn_id,
            evidence_turn_ids: item.evidence_turn_ids,
            owner: value.owner,
        }
    }
}

impl From<ArtifactWire> for ArtifactItem {
    fn from(wire: ArtifactWire) -> Self {
        let mut item = item(wire.id, wire.text, wire.status, wire.priority);
        item.last_touched_turn_id = wire.last_touched_turn_id;
        item.evidence_turn_ids = wire.evidence_turn_ids;
        Self {
            item,
            name: wire.name,
            kind: wire.kind,
            value: wire.value,
        }
    }
}

impl From<ArtifactItem> for ArtifactWire {
    fn from(value: ArtifactItem) -> Self {
        let item = value.item;
        Self {
            id: item.id,
            text: item.text,
            status: item.status,
            priority: item.priority,
            last_touched_turn_id: item.last_touched_turn_id,
            evidence_turn_ids: item.evidence_turn_ids,
            name: value.name,
            kind: value.kind,
            value: value.value,
        }
    }
}

impl From<PatchDecisionWire> for PatchDecision {
    fn from(wire: PatchDecisionWire) -> Self {
        let mut item = patch_item(wire.target_id, wire.text, wire.status, wire.priority);
        item.evidence_turn_ids = wire.evidence_turn_ids;
        Self {
            item,
            topic: wire.topic,
            decision: wire.decision,
        }
    }
}

impl From<PatchDecision> for PatchDecisionWire {
    fn from(value: PatchDecision) -> Self {
        let item = value.item;
        Self {
            target_id: item.target_id,
            text: item.text,
            status: item.status,
            priority: item.priority,
            evidence_turn_ids: item.evidence_turn_ids,
            topic: value.topic,
            decision: value.decision,
        }
    }
}

impl From<PatchOpenWire> for PatchOpenItem {
    fn from(wire: PatchOpenWire) -> Self {
        let mut item = patch_item(wire.target_id, wire.text, wire.status, wire.priority);
        item.evidence_turn_ids = wire.evidence_turn_ids;
        Self {
            item,
            owner: wire.owner,
        }
    }
}

impl From<PatchOpenItem> for PatchOpenWire {
    fn from(value: PatchOpenItem) -> Self {
        let item = value.item;
        Self {
            target_id: item.target_id,
            text: item.text,
            status: item.status,
            priority: item.priority,
            evidence_turn_ids: item.evidence_turn_ids,
            owner: value.owner,
        }
    }
}

impl From<PatchArtifactWire> for PatchArtifact {
    fn from(wire: PatchArtifactWire) -> Self {
        let mut item = patch_item(wire.target_id, wire.text, wire.status, wire.priority);
        item.evidence_turn_ids = wire.evidence_turn_ids;
        Self {
            item,
            name: wire.name,
            kind: wire.kind,
            value: wire.value,
        }
    }
}

impl From<PatchArtifact> for PatchArtifactWire {
    fn from(value: PatchArtifact) -> Self {
        let item = value.item;
        Self {
            target_id: item.target_id,
            text: item.text,
            status: item.status,
            priority: item.priority,
            evidence_turn_ids: item.evidence_turn_ids,
            name: value.name,
            kind: value.kind,
            value: value.value,
        }
    }
}
