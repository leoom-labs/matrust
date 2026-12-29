//! Shared block- and port-decoding helpers used by both the `.slx` reader
//! (`blocksim::slx::read`) and the `.mdl` reader (`blocksim::mdl`).
use crate::blocksim::{
    blocks::s4_modelref,
    diagram::{
        BlockRec, Diagram, Handles, MAX_BLOCKS, MAX_VALUE, PortKind, PortRef, Result,
        valid_position,
    },
    library::{self, LibBlock, PortCounts},
};
use std::collections::{BTreeMap, BTreeSet};

/// Aggregate decoded text budget across a single imported `.slx` or `.mdl` model
/// (matches `slx::opc::MAX_PART_BYTES`, 32 MiB), preventing default-amplification
/// blowups before allocating owned property strings.
pub const MAX_DECODED_MODEL_BYTES: usize = super::opc::MAX_PART_BYTES;

/// Running byte budget enforced while materializing owned block/config/signal
/// text during `.slx` and `.mdl` import.
pub(crate) struct DecodedBudget {
    used: usize,
    limit: usize,
}

impl DecodedBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self { used: 0, limit }
    }

    pub(crate) fn charge(&mut self, bytes: usize, context: &str) -> Result<()> {
        let next = self.used.saturating_add(bytes);
        if next > self.limit {
            return Err(format!(
                "{context}: decoded model text exceeds {} byte memory budget",
                self.limit
            ));
        }
        self.used = next;
        Ok(())
    }
}

/// Borrowed case-insensitive property map for a single import cascade tier
/// (`BlockDefaults`, `BlockParameterDefaults[bt]`, or one block's own properties).
/// Never clones property values; records case-insensitive duplicates within the
/// tier so ambiguous duplicates on recognized keys are rejected.
#[derive(Default)]
pub(crate) struct TierMap<'a> {
    entries: BTreeMap<String, (&'a str, &'a str)>,
    ambiguous: BTreeSet<String>,
}

impl<'a> TierMap<'a> {
    pub(crate) fn insert(
        &mut self,
        key: &'a str,
        val: &'a str,
        reject_exact_dup: bool,
    ) -> Result<()> {
        let low = key.to_ascii_lowercase();
        if let Some(&(prev_key, _)) = self.entries.get(&low) {
            if reject_exact_dup && prev_key == key {
                return Err(format!("SLX: duplicate parameter '{key}'"));
            }
            self.ambiguous.insert(low);
        } else {
            self.entries.insert(low, (key, val));
        }
        Ok(())
    }

    pub(crate) fn get(
        &self,
        key: &str,
        block_label: &str,
        tier_label: &str,
    ) -> Result<Option<&'a str>> {
        let low = key.to_ascii_lowercase();
        if self.ambiguous.contains(&low) {
            return Err(format!(
                "{block_label}: ambiguous duplicate parameter '{key}' in {tier_label}"
            ));
        }
        Ok(self.entries.get(&low).map(|&(_, v)| v))
    }
}

/// Owned case-insensitive property map used only for synthesized mask metadata
/// (`<Mask>` / `Simulink.Mask` / `flat_mask_pairs`).
#[derive(Default)]
pub(crate) struct OwnedTierMap {
    entries: BTreeMap<String, String>,
    ambiguous: BTreeSet<String>,
}

impl OwnedTierMap {
    pub(crate) fn insert(&mut self, key: &str, val: String) {
        let low = key.to_ascii_lowercase();
        match self.entries.entry(low) {
            std::collections::btree_map::Entry::Occupied(e) => {
                self.ambiguous.insert(e.key().clone());
            }
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(val);
            }
        }
    }

    pub(crate) fn insert_if_absent(&mut self, key: &str, val: String) {
        let low = key.to_ascii_lowercase();
        self.entries.entry(low).or_insert(val);
    }

    pub(crate) fn get(
        &self,
        key: &str,
        block_label: &str,
        tier_label: &str,
    ) -> Result<Option<&str>> {
        let low = key.to_ascii_lowercase();
        if self.ambiguous.contains(&low) {
            return Err(format!(
                "{block_label}: ambiguous duplicate parameter '{key}' in {tier_label}"
            ));
        }
        Ok(self.entries.get(&low).map(String::as_str))
    }
}

/// Borrowed view over the 4-tier import property cascade:
/// `own_props` > `mask_props` > `param_defaults[block_type]` > `block_defaults`.
pub(crate) struct LayeredProps<'a> {
    pub block_defaults: &'a TierMap<'a>,
    pub param_defaults: Option<&'a TierMap<'a>>,
    pub mask_props: Option<&'a OwnedTierMap>,
    pub own_props: &'a TierMap<'a>,
}

impl<'a> LayeredProps<'a> {
    pub(crate) fn get(&self, key: &str, block_label: &str) -> Result<Option<&'a str>> {
        let own = self.own_props.get(key, block_label, "block properties")?;
        let mask = match self.mask_props {
            Some(m) => m.get(key, block_label, "mask parameters")?,
            None => None,
        };
        let param_def = match self.param_defaults {
            Some(p) => p.get(key, block_label, "BlockParameterDefaults")?,
            None => None,
        };
        let blk_def = self.block_defaults.get(key, block_label, "BlockDefaults")?;
        Ok(own.or(mask).or(param_def).or(blk_def))
    }
}

/// Tracks explicit and implicit `Port` numbers for `Inport`/`Outport` blocks
/// within a single SLX `<System>` or MDL `System`.
#[derive(Default)]
pub(crate) struct SystemPortNumbers {
    used_inports: BTreeSet<usize>,
    implicit_inports: Vec<usize>,
    used_outports: BTreeSet<usize>,
    implicit_outports: Vec<usize>,
}

impl SystemPortNumbers {
    /// Registers an inserted `Inport` or `Outport` block `at`.
    /// Validates explicit port numbers (`1..=MAX_BLOCKS`, no duplicates) and
    /// queues implicit port blocks for gap-filling in [`Self::finish`].
    pub(crate) fn record(
        &mut self,
        d: &mut Diagram,
        at: usize,
        explicit_port: Option<&str>,
        block_label: &str,
    ) -> Result<()> {
        let is_inport = d.blocks[at].block_type == "Inport";
        let is_outport = d.blocks[at].block_type == "Outport";
        if !is_inport && !is_outport {
            return Ok(());
        }
        let (used, implicit, kind_label) = if is_inport {
            (&mut self.used_inports, &mut self.implicit_inports, "Inport")
        } else {
            (
                &mut self.used_outports,
                &mut self.implicit_outports,
                "Outport",
            )
        };
        if let Some(port_str) = explicit_port {
            let trimmed = port_str.trim();
            let num: usize = trimmed.parse().map_err(|_| {
                format!(
                    "{block_label}: invalid {kind_label} Port '{port_str}' (must be a positive integer)"
                )
            })?;
            if num == 0 || num > MAX_BLOCKS {
                return Err(format!(
                    "{block_label}: invalid {kind_label} Port '{port_str}' (must be in 1..={MAX_BLOCKS})"
                ));
            }
            if !used.insert(num) {
                return Err(format!(
                    "{block_label}: duplicate {kind_label} Port {num} in system"
                ));
            }
            if let Some(k) = d.blocks[at].param_index("Port") {
                d.blocks[at].params[k].1 = num.to_string();
            }
        } else {
            implicit.push(at);
        }
        Ok(())
    }

    /// Assigns the smallest unused positive port numbers to all implicit
    /// `Inport`/`Outport` blocks in this system and rejects out-of-range explicit
    /// port numbers that exceed the system's port count.
    pub(crate) fn finish(&mut self, d: &mut Diagram, system_label: &str) -> Result<()> {
        for (used, implicit, kind_label) in [
            (&mut self.used_inports, &self.implicit_inports, "Inport"),
            (&mut self.used_outports, &self.implicit_outports, "Outport"),
        ] {
            let mut next = 1usize;
            for &at in implicit {
                while used.contains(&next) {
                    next += 1;
                }
                used.insert(next);
                if let Some(k) = d.blocks[at].param_index("Port") {
                    d.blocks[at].params[k].1 = next.to_string();
                }
                next += 1;
            }
            let total = used.len();
            if let Some(&max_port) = used.iter().next_back()
                && max_port > total
            {
                return Err(format!(
                    "{system_label}: {kind_label} Port {max_port} exceeds {kind_label} count {total}"
                ));
            }
        }
        Ok(())
    }
}

/// Parses a Simulink `[left, top, right, bottom]` (or space-separated)
/// position rectangle and validates it with [`valid_position`].
pub(crate) fn parse_position(text: &str, block_label: &str) -> Result<[f64; 4]> {
    let bad = || format!("{block_label}: invalid Position '{text}'");
    let inner = text
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or_else(bad)?;
    let nums: Vec<f64> = inner
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f64>().map_err(|_| bad()))
        .collect::<Result<_>>()?;
    let [l, t, r, b] = nums.as_slice() else {
        return Err(bad());
    };
    let pos = [*l, *t, *r, *b];
    if !valid_position(pos) {
        return Err(bad());
    }
    Ok(pos)
}

/// Normalizes a `Reference` block's `SourceBlock` path (newlines to spaces,
/// leading `Simulink/` lowercased to `simulink/`).
pub(crate) fn normalize_source_block(raw: &str) -> String {
    let cleaned = raw.replace("\r\n", " ").replace(['\n', '\r'], " ");
    if let Some(rest) = cleaned.strip_prefix("Simulink/") {
        format!("simulink/{rest}")
    } else {
        cleaned
    }
}

/// Collapses runs of ASCII spaces into a single space.
pub(crate) fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

/// Resolves a block's [`LibBlock`] row from `block_type`, resolved `mask_type`,
/// and layered block properties (handling `Reference` blocks, MatRust user
/// `SubSystem`s, `MATLAB Function`, masked library blocks, and primitives);
/// `None` for a block the library does not have, see [`ForeignBlocks`].
pub(crate) fn resolve_library_row(
    block_type: &str,
    mask_type: &str,
    block_label: &str,
    props: &LayeredProps<'_>,
    collapse_ref_spaces: bool,
) -> Result<Option<&'static LibBlock>> {
    if block_type == "Reference" {
        let raw_src = props.get("SourceBlock", block_label)?.unwrap_or("");
        let src_norm = normalize_source_block(raw_src);
        let src_type = props.get("SourceType", block_label)?.unwrap_or("");
        if !src_norm.is_empty() {
            if let Ok(row) = library::lookup(&src_norm) {
                return Ok(Some(row));
            }
            if collapse_ref_spaces {
                let collapsed = collapse_spaces(&src_norm);
                if collapsed != src_norm
                    && let Ok(row) = library::lookup(&collapsed)
                {
                    return Ok(Some(row));
                }
            }
        }
        if src_type.is_empty() {
            return Ok(None);
        }
        return Ok(library::row_for("SubSystem", src_type)
            .or_else(|| library::row_for("S-Function", src_type)));
    }

    if block_type == "SubSystem" {
        if props
            .get("MatRustUserSubSystem", block_label)?
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
        {
            return Ok(library::row_for("SubSystem", ""));
        }
        if props
            .get("SFBlockType", block_label)?
            .is_some_and(|v| v.trim() == "Chart")
        {
            return Ok(library::row_for("SubSystem", "Stateflow"));
        }
        if props
            .get("SFBlockType", block_label)?
            .is_some_and(|v| v.trim() == "MATLAB Function")
            && let Some(row) = library::row_for("SubSystem", "MATLAB Function")
        {
            return Ok(Some(row));
        }
        if !mask_type.is_empty()
            && let Some(row) = library::row_for("SubSystem", mask_type)
        {
            return Ok(Some(row));
        }
        return Ok(library::row_for("SubSystem", ""));
    }

    if !mask_type.is_empty()
        && let Some(row) = library::row_for(block_type, mask_type)
    {
        return Ok(Some(row));
    }

    Ok(library::row_for(block_type, ""))
}

/// Libraries of physical blocks, by the start of a `SourceBlock` path.
const SIMSCAPE_LIBRARIES: &[&str] = &[
    "fl_lib",
    "nesl_utility",
    "sdl_lib",
    "ee_lib",
    "elec_lib",
    "sm_lib",
    "sh_lib",
    "SimscapeFluids_lib",
];

/// The blocks of a model file that the library does not have. The whole file
/// is read before they are reported, so the user hears of all of them at once.
#[derive(Default)]
pub(crate) struct ForeignBlocks {
    /// The library they come from (`None`: a block type of its own), and for
    /// each block its place in the model and its kind.
    groups: Vec<(Option<String>, Vec<String>)>,
}

impl ForeignBlocks {
    pub(crate) fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Notes a block without a row, `path` being its place in the model.
    pub(crate) fn add(
        &mut self,
        path: &str,
        block_type: &str,
        mask_type: &str,
        props: &LayeredProps<'_>,
        block_label: &str,
    ) -> Result<()> {
        let one_line = |s: &str| collapse_spaces(&s.replace(['\n', '\r'], " "));
        let source = normalize_source_block(props.get("SourceBlock", block_label)?.unwrap_or(""));
        let source_type = props.get("SourceType", block_label)?.unwrap_or("");
        let simscape = block_type.starts_with("Simscape") || block_type == "PMIOPort";
        let library = source.split('/').next().unwrap_or("");
        let from = if simscape || SIMSCAPE_LIBRARIES.contains(&library) {
            Some("Simscape".to_string())
        } else if block_type == "Reference" && !["", "simulink"].contains(&library) {
            Some(format!("the library '{library}'"))
        } else {
            None
        };
        let kind = [
            source_type,
            source.rsplit('/').next().unwrap_or(""),
            mask_type,
            block_type,
        ]
        .into_iter()
        .map(str::trim)
        .find(|kind| !kind.is_empty())
        .map(one_line)
        .unwrap_or_default();
        let path = one_line(path);
        let named = if path.rsplit('/').next() == Some(kind.as_str()) {
            format!("'{path}'")
        } else {
            format!("'{path}' ({kind})")
        };
        match self.groups.iter_mut().find(|(group, _)| *group == from) {
            Some((_, blocks)) => blocks.push(named),
            None => self.groups.push((from, vec![named])),
        }
        Ok(())
    }

    /// What the user has to know: which blocks, where they come from and what
    /// to do.
    pub(crate) fn message(&self) -> String {
        const NAMED: usize = 8;
        let count: usize = self.groups.iter().map(|(_, blocks)| blocks.len()).sum();
        let mut text = if count == 1 {
            "it has a block that MatRust does not have.\n".to_string()
        } else {
            "it has blocks that MatRust does not have.\n".to_string()
        };
        for (from, blocks) in &self.groups {
            let (last, first) = blocks.split_last().expect("a group has a block");
            let names = if first.is_empty() {
                last.clone()
            } else if first.len() < NAMED {
                format!("{} and {last}", first.join(", "))
            } else {
                let more = blocks.len() - NAMED;
                format!("{} and {more} more", first[..NAMED].join(", "))
            };
            let (come, are) = if first.is_empty() {
                ("comes", "is")
            } else {
                ("come", "are")
            };
            text.push_str(&names);
            text.push_str(&match from.as_deref() {
                Some("Simscape") => {
                    format!(" {come} from Simscape. MatRust has no physical blocks.\n")
                }
                Some(library) => format!(" {come} from {library}.\n"),
                None => format!(" {are} not in the block library.\n"),
            });
        }
        text.push_str(if count == 1 {
            "Remove this block from the model, or ask for a version of the model without it"
        } else {
            "Remove these blocks from the model, or ask for a version of the model without them"
        });
        text
    }
}

/// The path of block `name` in the subsystem `parent_scope`.
pub(crate) fn path_in_model(parent_scope: &str, name: &str) -> String {
    if parent_scope.is_empty() {
        name.to_string()
    } else {
        format!("{parent_scope}/{name}")
    }
}

/// Applies dialog parameters and block attributes from `props` onto `rec`,
/// enforcing `MAX_VALUE` and the aggregate `budget` before allocating owned
/// values, and maps `BlockMirror="on"` to `Orientation="left"` when
/// `Orientation` is not explicitly set.
pub(crate) fn apply_block_props_and_mirror(
    rec: &mut BlockRec,
    props: &LayeredProps<'_>,
    skip_keys: &[&str],
    block_label: &str,
    budget: &mut DecodedBudget,
) -> Result<()> {
    budget.charge(rec.name.len().saturating_add(rec.parent.len()), block_label)?;
    for (k, slot) in &mut rec.params {
        if skip_keys.iter().any(|sk| sk.eq_ignore_ascii_case(k)) {
            budget.charge(slot.len(), block_label)?;
            continue;
        }
        if let Some(v) = props.get(k, block_label)? {
            if v.len() > MAX_VALUE {
                return Err(format!(
                    "{block_label}: parameter '{k}' exceeds {MAX_VALUE} bytes"
                ));
            }
            budget.charge(v.len(), block_label)?;
            *slot = v.to_owned();
        } else {
            budget.charge(slot.len(), block_label)?;
        }
    }
    for (k, slot) in &mut rec.attrs {
        if skip_keys.iter().any(|sk| sk.eq_ignore_ascii_case(k)) {
            budget.charge(slot.len(), block_label)?;
            continue;
        }
        if let Some(v) = props.get(k, block_label)? {
            if v.len() > MAX_VALUE {
                return Err(format!(
                    "{block_label}: attribute '{k}' exceeds {MAX_VALUE} bytes"
                ));
            }
            budget.charge(v.len(), block_label)?;
            *slot = v.to_owned();
        } else {
            budget.charge(slot.len(), block_label)?;
        }
    }

    // Map BlockMirror "on" -> Orientation "left" when Orientation is not explicitly set.
    let own_orientation = props
        .own_props
        .get("Orientation", block_label, "block properties")?
        .is_some();
    let own_mirror_on = props
        .own_props
        .get("BlockMirror", block_label, "block properties")?
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"));
    let default_mirror_on = props.get("Orientation", block_label)?.is_none()
        && props
            .get("BlockMirror", block_label)?
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"));
    if ((!own_orientation && own_mirror_on) || default_mirror_on)
        && let Some(ai) = rec.attr_index("Orientation")
    {
        rec.attrs[ai].1 = "left".to_owned();
    }
    Ok(())
}

/// Finalizes a `ModelReference` block's `ModelName` / `ModelNameDialog` pair
/// and explicit `[nin, nout]` port counts after insertion.
/// A Level-2 MATLAB S-Function keeps the port counts saved in its `Ports`
/// property (`[in, out, ...]`; missing entries are 0): its setup is not run
/// while a file loads.
pub(crate) fn finalize_msfcn(
    d: &mut Diagram,
    at: usize,
    props: &LayeredProps<'_>,
    handles: &mut Handles,
    block_label: &str,
) -> Result<()> {
    if d.blocks[at].block_type != "M-S-Function" {
        return Ok(());
    }
    let Some(text) = props.get("Ports", block_label)? else {
        return Ok(());
    };
    let inner = text.trim().trim_start_matches('[').trim_end_matches(']');
    let nums: Option<Vec<usize>> = inner
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().ok())
        .collect();
    let Some(nums) = nums else {
        return Err(format!("{block_label}: invalid Ports '{text}'"));
    };
    let inputs = nums.first().copied().unwrap_or(0);
    let outputs = nums.get(1).copied().unwrap_or(0);
    if inputs > library::MAX_PORTS || outputs > library::MAX_PORTS {
        return Err(format!("{block_label}: too many ports in '{text}'"));
    }
    d.set_block_port_counts(
        at,
        PortCounts {
            inputs,
            outputs,
            state: 0,
        },
        handles,
    );
    Ok(())
}

/// Returns `Ok(true)` if the block had no explicit `Ports` property and its
/// port counts must be inferred from wires / verified against the child model.
pub(crate) fn finalize_model_reference(
    d: &mut Diagram,
    at: usize,
    props: &LayeredProps<'_>,
    handles: &mut Handles,
    block_label: &str,
) -> Result<bool> {
    if d.blocks[at].block_type != "ModelReference" {
        return Ok(false);
    }
    let (raw, canonical) = s4_modelref::model_name_of(&d.blocks[at]);
    if !canonical.is_empty() {
        if let Some(k) = d.blocks[at].param_index("ModelName")
            && d.blocks[at].params[k].1.trim().is_empty()
        {
            d.blocks[at].params[k].1 = canonical.clone();
        }
        if let Some(k) = d.blocks[at].param_index("ModelNameDialog")
            && d.blocks[at].params[k].1.trim().is_empty()
        {
            d.blocks[at].params[k].1 = raw;
        }
    }
    if let Some(ports_str) = props.get("Ports", block_label)?
        && let Some((nin, nout)) = s4_modelref::parse_ports_bracket(ports_str)
    {
        d.set_block_port_counts(
            at,
            PortCounts {
                inputs: nin,
                outputs: nout,
                state: 0,
            },
            handles,
        );
        return Ok(false);
    }
    d.inferred_modelref_ports.push(at);
    Ok(true)
}

/// Applies signal metadata (`Name`, `DataLogging`) from a single `Port` block
/// child's property map onto `d`.
pub(crate) fn apply_port_signal_props(
    d: &mut Diagram,
    block_idx: usize,
    props: &BTreeMap<String, String>,
    block_label: &str,
    port_prefix: &str,
    wrap_err: impl Fn(String) -> String,
) -> Result<()> {
    let Some(num_str) = props.get("PortNumber") else {
        return Err(format!("{block_label}: {port_prefix} missing PortNumber"));
    };
    let port: usize = num_str
        .trim()
        .parse()
        .map_err(|_| format!("{block_label}: invalid PortNumber '{num_str}'"))?;
    if port == 0 {
        return Err(format!("{block_label}: PortNumber must be >= 1"));
    }
    let port_type = props
        .get("PortType")
        .map(|s| s.trim())
        .unwrap_or("out")
        .to_ascii_lowercase();
    let kind = match port_type.as_str() {
        "out" => PortKind::Outport,
        "state" => PortKind::State,
        "in" | "enable" | "trigger" | "ifaction" => return Ok(()),
        other => {
            return Err(format!("{block_label}: unsupported PortType '{other}'"));
        }
    };
    let sig_name = props.get("Name").cloned().unwrap_or_default();
    let logged = props
        .get("DataLogging")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"));
    if !sig_name.is_empty() || logged {
        d.set_signal(
            PortRef {
                block: block_idx,
                port,
                kind,
            },
            |s| {
                if !sig_name.is_empty() {
                    s.name = sig_name;
                }
                if logged {
                    s.logged = true;
                }
            },
        )
        .map_err(wrap_err)?;
    }
    Ok(())
}
