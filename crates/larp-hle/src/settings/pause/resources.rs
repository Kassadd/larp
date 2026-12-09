//! Edits the two known RBF resources using bytes read from the title.
//! Offsets are relative to the complete, hash-checked Series 1.0.2.1 resources.

use std::{ops::Range, sync::OnceLock};

pub(super) const PREFIX_LEN: usize = 4096;

pub(super) struct Resource {
    prefix: &'static str,
    original: &'static str,
    pub size: usize,
    edit: fn(&[u8]) -> Vec<u8>,
    pub patched: OnceLock<Vec<u8>>,
}

impl Resource {
    pub fn matches(&self, prefix: blake3::Hash) -> bool {
        prefix.to_hex().as_str() == self.prefix
    }

    pub fn patch(&self, original: &[u8]) -> Option<Vec<u8>> {
        (blake3::hash(original).to_hex().as_str() == self.original).then(|| (self.edit)(original))
    }
}

pub(super) static RESOURCES: [Resource; 2] = [
    Resource {
        prefix: "60a78c146b9d12f379a708de591e7bb83165c218541c32ced23c6c14438ceebd",
        original: "59c81740e002a54dceca862864511dc964e4be007b849cf9b01739eec336feb5",
        size: 106_766,
        edit: screen,
        patched: OnceLock::new(),
    },
    Resource {
        prefix: "0f78236c8ecf2d1c0c363416a0a29638e1fdd687cbba7749a5dd0f3f897875f0",
        original: "22339b366acc34cad6db56ebf0ce7b7a7be8a9aa7a6ee0f015c8555ae278a0d4",
        size: 10_614,
        edit: flow,
        patched: OnceLock::new(),
    },
];

/// The selected object has already declared all the descriptors it uses.
/// Its clone only changes values, retaining the existing name indices.
fn clone_object(
    source: &[u8],
    span: Range<usize>,
    edits: &[(Range<usize>, &str, bool)],
) -> Vec<u8> {
    let mut result = Vec::new();
    let mut cursor = span.start;
    for (range, value, nul_terminated) in edits {
        result.extend_from_slice(&source[cursor..range.start]);
        if *nul_terminated {
            result.extend_from_slice(&((value.len() + 1) as u32).to_le_bytes());
            result.extend_from_slice(value.as_bytes());
            result.push(0);
        } else {
            result.extend_from_slice(&(value.len() as u16).to_le_bytes());
            result.extend_from_slice(value.as_bytes());
        }
        cursor = range.end;
    }
    result.extend_from_slice(&source[cursor..span.end]);
    result
}

fn screen(source: &[u8]) -> Vec<u8> {
    let row = clone_object(
        source,
        42_533..49_476,
        &[
            (43_104..43_120, "to_larp_settings", true),
            (44_918..44_948, "PREFAB_List_Item_LarpSettings", true),
            (48_906..48_922, "LARP_PAUSE_SETTINGS", true),
        ],
    );
    let mods = clone_object(
        source,
        42_533..49_476,
        &[
            (43_104..43_120, "to_larp_mods", true),
            (44_918..44_948, "PREFAB_List_Item_LarpMods", true),
            (46_404..46_423, "index_task_log", true),
            (46_897..46_922, "index_task_log_focus", true),
            (48_906..48_922, "LARP_PAUSE_MODS", true),
        ],
    );
    let (before, after) = source.split_at(49_476);
    [before, &row, &mods, after].concat()
}

fn flow(source: &[u8]) -> Vec<u8> {
    let link = clone_object(
        source,
        3_909..3_983,
        &[
            (3_919..3_932, "to_larp_settings", false),
            (3_958..3_975, "larp_settings_event", true),
        ],
    );
    let event = clone_object(
        source,
        8_026..8_187,
        &[
            (8_044..8_063, "larp_settings_event", true),
            (8_111..8_125, "LARP_OPEN_SETTINGS", true),
        ],
    );
    let mods_link = clone_object(
        source,
        3_909..3_983,
        &[(3_919..3_932, "to_larp_mods", false), (3_958..3_975, "larp_mods_event", true)],
    );
    let mods_event = clone_object(
        source,
        8_026..8_187,
        &[(8_044..8_063, "larp_mods_event", true), (8_111..8_125, "LARP_OPEN_MODS", true)],
    );
    let return_link = clone_object(source, 5_436..5_540, &[(5_454..5_460, "next", false)]);
    let close_objects = [0xff; 4];
    [
        &source[..3_983],
        &link,
        &mods_link,
        &source[3_983..10_323],
        &event,
        &return_link,
        &close_objects,
        &mods_event,
        &return_link,
        &close_objects,
        &source[10_323..],
    ]
    .concat()
}
