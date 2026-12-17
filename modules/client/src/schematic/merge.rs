//! Client-side single-line merge view.
//!
//! The world stores only per-line merge anchors. This module derives, from the
//! current world and the client resource pack, the port-group graph, each
//! line's merge closure, activation and foldability, the effective merge state
//! of every port group, and the display segments that collapse physical lines
//! connecting the same pair of port groups. Nothing here is written back to the
//! world.

use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::registry::element::ElementPort;
use ccineud_common::world::{Element, ElementPortRef, Line, World};
use ccineud_util::id::Id;

use crate::resources::Resources;

/// One port group of one element instance.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct PortGroupRef {
    /// Owning element instance.
    pub element: Id<Element>,
    /// Port group index inside the element's single-line model.
    pub group: u16,
}

/// Key of one displayed line constraint.
///
/// An unmerged line keeps its physical identity; a merged segment is keyed by
/// the unordered pair of port groups it connects and has no world identity.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SegmentKey {
    /// One physical line that is not folded.
    Line(Id<Line>),
    /// One merged display segment between two port groups.
    Merged {
        /// Lower endpoint port group.
        from: PortGroupRef,
        /// Higher endpoint port group.
        to: PortGroupRef,
    },
}

/// One displayed line constraint and its physical members.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplaySegment {
    /// Local key used by the route cache.
    pub key: SegmentKey,
    /// Physical line that provides geometry and labels.
    pub representative: Id<Line>,
    /// Physical lines folded into this segment, sorted by local slot.
    pub members: Vec<Id<Line>>,
    /// Endpoint port groups of a merged segment.
    pub from: Option<PortGroupRef>,
    /// Other endpoint port group of a merged segment.
    pub to: Option<PortGroupRef>,
}

/// Derived state of one line's merge closure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LineClosure {
    /// At least one line in the component carries a merge anchor.
    pub active: bool,
    /// Every port group in the component has at most one opposite group.
    pub foldable: bool,
    /// Physical lines of the component, sorted by local slot.
    pub lines: Vec<Id<Line>>,
}

impl LineClosure {
    /// Whether the component is displayed merged.
    pub(crate) fn effective(&self) -> bool {
        self.active && self.foldable
    }
}

/// One resource binding or symbol resolution error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergeError {
    /// Element the error belongs to.
    pub element: Id<Element>,
    /// Human-readable reason.
    pub message: Box<str>,
}

/// Invalidations discovered by one merge-view refresh.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MergeChanges {
    /// Display-segment keys whose presence, membership or representative
    /// changed.
    pub segments: BTreeSet<SegmentKey>,
    /// Physical lines whose closure state changed or whose segment appeared or
    /// disappeared.
    pub lines: BTreeSet<Id<Line>>,
    /// Elements whose port-group merge state changed, so their selected symbol
    /// geometry may change.
    pub elements: BTreeSet<Id<Element>>,
}

impl MergeChanges {
    /// Whether nothing changed.
    pub(crate) fn is_empty(&self) -> bool {
        self.segments.is_empty() && self.lines.is_empty() && self.elements.is_empty()
    }
}

/// Validated single-line model binding of one element.
#[derive(Clone, Debug)]
struct ElementBinding {
    valid: bool,
    /// Port group of each external port, when valid.
    port_group: Vec<u16>,
    /// Merge group of each port group, when valid.
    merge_groups: Vec<u16>,
}

impl ElementBinding {
    fn group_of(&self, port: ElementPort) -> Option<u16> {
        if !self.valid {
            return None;
        }
        self.port_group.get(usize::from(port.index())).copied()
    }
}

/// Derived merge state of one document.
pub(crate) struct MergeView {
    bindings: BTreeMap<Id<Element>, ElementBinding>,
    group_merged: BTreeMap<PortGroupRef, bool>,
    closures: BTreeMap<Id<Line>, LineClosure>,
    segments: BTreeMap<SegmentKey, DisplaySegment>,
    line_segments: BTreeMap<Id<Line>, SegmentKey>,
    errors: Vec<MergeError>,
    resources_generation: u64,
    initialized: bool,
    dirty: bool,
}

impl Default for MergeView {
    fn default() -> MergeView {
        MergeView::new()
    }
}

impl MergeView {
    /// Creates an empty view; the first refresh performs a full build.
    pub(crate) fn new() -> MergeView {
        MergeView {
            bindings: BTreeMap::new(),
            group_merged: BTreeMap::new(),
            closures: BTreeMap::new(),
            segments: BTreeMap::new(),
            line_segments: BTreeMap::new(),
            errors: Vec::new(),
            resources_generation: u64::MAX,
            initialized: false,
            dirty: false,
        }
    }

    /// Marks the derived state stale after a merge-relevant world edit.
    pub(crate) fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Rebuilds the derived state when needed and returns what changed.
    pub(crate) fn refresh(
        &mut self,
        world: &World,
        resources: &Resources,
        bindings: &ResourceBindings,
    ) -> MergeChanges {
        let generation = resources.generation();
        let resource_changed = generation != self.resources_generation;
        if self.initialized && !self.dirty && !resource_changed {
            return MergeChanges::default();
        }
        let old_closures = std::mem::take(&mut self.closures);
        let old_group_merged = std::mem::take(&mut self.group_merged);
        let old_segments = std::mem::take(&mut self.segments);
        let old_line_segments = std::mem::take(&mut self.line_segments);
        self.rebuild(world, resources, bindings, resource_changed);
        let mut changes = MergeChanges::default();
        for (line, new_closure) in &self.closures {
            let old = old_closures.get(line);
            if old != Some(new_closure) {
                changes.lines.insert(*line);
                if let Some(old) = old {
                    changes.lines.extend(old.lines.iter().copied());
                }
                changes.lines.extend(new_closure.lines.iter().copied());
            }
        }
        for (line, old_closure) in &old_closures {
            if !self.closures.contains_key(line) {
                changes.lines.insert(*line);
                changes.lines.extend(old_closure.lines.iter().copied());
            }
        }
        for (key, segment) in &self.segments {
            if old_segments.get(key) != Some(segment) {
                changes.segments.insert(*key);
            }
        }
        for key in old_segments.keys() {
            if !self.segments.contains_key(key) {
                changes.segments.insert(*key);
            }
        }
        for (line, key) in &old_line_segments {
            if self.line_segments.get(line) != Some(key) {
                changes.segments.insert(*key);
            }
            if let Some(new_key) = self.line_segments.get(line) {
                if new_key != key {
                    changes.segments.insert(*new_key);
                }
            }
        }
        for (line, key) in &self.line_segments {
            if !old_line_segments.contains_key(line) {
                changes.segments.insert(*key);
            }
        }
        let mut elements: BTreeSet<Id<Element>> = BTreeSet::new();
        for key in old_group_merged.keys() {
            elements.insert(key.element);
        }
        for key in self.group_merged.keys() {
            elements.insert(key.element);
        }
        for element in elements {
            let old = old_group_merged
                .iter()
                .filter(|(key, _)| key.element == element)
                .map(|(key, value)| (key.group, *value))
                .collect::<BTreeMap<_, _>>();
            let new = self
                .group_merged
                .iter()
                .filter(|(key, _)| key.element == element)
                .map(|(key, value)| (key.group, *value))
                .collect::<BTreeMap<_, _>>();
            if old != new {
                changes.elements.insert(element);
            }
        }
        self.resources_generation = generation;
        self.initialized = true;
        self.dirty = false;
        changes
    }

    fn rebuild(
        &mut self,
        world: &World,
        resources: &Resources,
        resource_bindings: &ResourceBindings,
        _resource_changed: bool,
    ) {
        self.bindings.clear();
        self.group_merged.clear();
        self.closures.clear();
        self.segments.clear();
        self.line_segments.clear();
        self.errors.clear();

        let mut vertices: Vec<PortGroupRef> = Vec::new();
        let mut errors: Vec<MergeError> = Vec::new();
        for (index, instance) in world.data.elements.iter() {
            let element = Id::new(index);
            let key = world.behavior_pack().element_def.key_of(instance.proto);
            let definition = world.behavior_pack().element_def.get(instance.proto);
            let binding = resource_bindings.element(instance.proto);
            let (model, error) = match (key, definition, binding) {
                (Some(_), Some(_), Some(binding)) if binding.one_line_error.is_none() => {
                    let model = binding
                        .one_line_model
                        .and_then(|id| resources.one_line_model_at(id));
                    match model {
                        Some(model) => (Some(model), None),
                        None => (None, Some("single-line model is invalid".to_owned())),
                    }
                }
                (Some(_), Some(_), Some(binding)) => (
                    None,
                    binding
                        .one_line_error
                        .as_ref()
                        .map(|message| message.to_string())
                        .or_else(|| Some("single-line model is invalid".to_owned())),
                ),
                (Some(_), Some(_), None) => (
                    None,
                    Some("element definition is not bound to a resource model".to_owned()),
                ),
                _ => (
                    None,
                    Some("element definition is not in the behavior pack".to_owned()),
                ),
            };
            match (model, error) {
                (Some(model), None) => {
                    let port_group = model.port_group.clone();
                    let merge_groups = model
                        .port_group_def
                        .iter()
                        .map(|definition| definition.merge_group)
                        .collect();
                    for group in 0..model.port_group_def.len() {
                        vertices.push(PortGroupRef {
                            element,
                            group: group as u16,
                        });
                    }
                    self.bindings.insert(
                        element,
                        ElementBinding {
                            valid: true,
                            port_group,
                            merge_groups,
                        },
                    );
                }
                (_, error) => {
                    let reason = error.unwrap_or_else(|| "single-line model is invalid".to_owned());
                    let message = match key {
                        Some(key) => format!("element `{key}`: {reason}"),
                        None => reason,
                    };
                    errors.push(MergeError {
                        element,
                        message: message.into_boxed_str(),
                    });
                    self.bindings.insert(
                        element,
                        ElementBinding {
                            valid: false,
                            port_group: Vec::new(),
                            merge_groups: Vec::new(),
                        },
                    );
                }
            }
        }

        vertices.sort();
        let mut vertex_index: BTreeMap<PortGroupRef, usize> = BTreeMap::new();
        for (index, vertex) in vertices.iter().enumerate() {
            vertex_index.insert(*vertex, index);
        }
        let mut union = UnionFind::new(vertices.len());

        for (index, _) in world.data.elements.iter() {
            let element = Id::new(index);
            let Some(binding) = self.bindings.get(&element) else {
                continue;
            };
            if !binding.valid {
                continue;
            }
            let merge_groups = binding.merge_groups.clone();
            let mut first_of_group: BTreeMap<u16, usize> = BTreeMap::new();
            for (group, merge_group) in merge_groups.iter().enumerate() {
                let vertex = PortGroupRef {
                    element,
                    group: group as u16,
                };
                let Some(&index) = vertex_index.get(&vertex) else {
                    continue;
                };
                if let Some(previous) = first_of_group.get(merge_group).copied() {
                    union.union(previous, index);
                } else {
                    first_of_group.insert(*merge_group, index);
                }
            }
        }

        let mut line_ends: BTreeMap<Id<Line>, (Option<PortGroupRef>, Option<PortGroupRef>)> =
            BTreeMap::new();
        for (index, _) in world.data.lines.iter() {
            let line = Id::new(index);
            let from = self.group_of_port(line_endpoint_port(world, line, true));
            let to = self.group_of_port(line_endpoint_port(world, line, false));
            if let (Some(from), Some(to)) = (from, to) {
                if let (Some(&a), Some(&b)) = (vertex_index.get(&from), vertex_index.get(&to)) {
                    union.union(a, b);
                }
            }
            line_ends.insert(line, (from, to));
        }

        #[derive(Default)]
        struct BuildComponent {
            groups: Vec<PortGroupRef>,
            lines: Vec<Id<Line>>,
            unresolved: bool,
        }
        let mut components: Vec<BuildComponent> = Vec::new();
        let mut root_component: BTreeMap<usize, usize> = BTreeMap::new();
        let mut group_component: BTreeMap<PortGroupRef, usize> = BTreeMap::new();
        for (index, vertex) in vertices.iter().enumerate() {
            let root = union.find(index);
            let component = match root_component.get(&root).copied() {
                Some(component) => component,
                None => {
                    let component = components.len();
                    components.push(BuildComponent::default());
                    root_component.insert(root, component);
                    component
                }
            };
            components[component].groups.push(*vertex);
            group_component.insert(*vertex, component);
        }
        for (line, (from, to)) in &line_ends {
            let component = match (from, to) {
                (Some(from), _) => group_component[from],
                (None, Some(to)) => group_component[to],
                (None, None) => {
                    let component = components.len();
                    components.push(BuildComponent {
                        groups: Vec::new(),
                        lines: Vec::new(),
                        unresolved: true,
                    });
                    component
                }
            };
            let entry = &mut components[component];
            entry.lines.push(*line);
            if from.is_none() || to.is_none() {
                entry.unresolved = true;
            }
        }

        let mut active = vec![false; components.len()];
        let mut foldable = vec![true; components.len()];
        for (component_index, component) in components.iter().enumerate() {
            active[component_index] = component.lines.iter().any(|line| {
                world
                    .data
                    .lines
                    .get(line.index())
                    .is_some_and(|instance| instance.merge_anchor)
            });
            if component.unresolved {
                foldable[component_index] = false;
                continue;
            }
            let mut ok = true;
            for group in &component.groups {
                let mut other: Option<PortGroupRef> = None;
                for line in &component.lines {
                    let (from, to) = line_ends[line];
                    let opposite = if from == Some(*group) {
                        to
                    } else if to == Some(*group) {
                        from
                    } else {
                        continue;
                    };
                    let Some(opposite) = opposite else {
                        ok = false;
                        break;
                    };
                    match other {
                        Some(previous) if previous != opposite => {
                            ok = false;
                            break;
                        }
                        _ => other = Some(opposite),
                    }
                }
                if !ok {
                    break;
                }
            }
            foldable[component_index] = ok;
        }

        let mut closures: BTreeMap<Id<Line>, LineClosure> = BTreeMap::new();
        for (component_index, component) in components.iter().enumerate() {
            let lines: Vec<Id<Line>> = component.lines.clone();
            let mut sorted = lines.clone();
            sorted.sort();
            for line in lines {
                closures.insert(
                    line,
                    LineClosure {
                        active: active[component_index],
                        foldable: foldable[component_index],
                        lines: sorted.clone(),
                    },
                );
            }
            if active[component_index] && foldable[component_index] {
                for group in &component.groups {
                    self.group_merged.insert(*group, true);
                }
            } else {
                for group in &component.groups {
                    self.group_merged.insert(*group, false);
                }
            }
        }

        let mut members: BTreeMap<SegmentKey, Vec<Id<Line>>> = BTreeMap::new();
        for (index, _) in world.data.lines.iter() {
            let line = Id::new(index);
            let closure = closures.get(&line);
            let effective = closure.is_some_and(LineClosure::effective);
            let key = match line_ends.get(&line).copied() {
                Some((Some(from), Some(to))) if effective => {
                    let (from, to) = if from <= to { (from, to) } else { (to, from) };
                    SegmentKey::Merged { from, to }
                }
                _ => SegmentKey::Line(line),
            };
            self.line_segments.insert(line, key);
            members.entry(key).or_default().push(line);
        }
        for (key, mut lines) in members {
            lines.sort();
            let representative = lines[0];
            let (from, to) = match key {
                SegmentKey::Merged { from, to } => (Some(from), Some(to)),
                SegmentKey::Line(_) => (None, None),
            };
            self.segments.insert(
                key,
                DisplaySegment {
                    key,
                    representative,
                    members: lines,
                    from,
                    to,
                },
            );
        }
        self.closures = closures;

        self.errors = errors;
    }

    fn group_of_port(&self, port: ElementPortRef) -> Option<PortGroupRef> {
        let binding = self.bindings.get(&port.element)?;
        let group = binding.group_of(port.port)?;
        Some(PortGroupRef {
            element: port.element,
            group,
        })
    }

    /// Derived closure state of one line, if the line exists in the view.
    pub(crate) fn line_closure(&self, line: Id<Line>) -> Option<&LineClosure> {
        self.closures.get(&line)
    }

    /// Whether one port group is displayed merged.
    pub(crate) fn port_group_merged(&self, element: Id<Element>, group: u16) -> bool {
        self.group_merged
            .get(&PortGroupRef { element, group })
            .copied()
            .unwrap_or(false)
    }

    /// Port group of one external port, when the element's model is valid.
    pub(crate) fn port_group_of(&self, port: ElementPortRef) -> Option<u16> {
        let binding = self.bindings.get(&port.element)?;
        binding.group_of(port.port)
    }

    /// Whether the element's single-line model bound successfully.
    pub(crate) fn element_model_valid(&self, element: Id<Element>) -> bool {
        self.bindings
            .get(&element)
            .is_some_and(|binding| binding.valid)
    }

    /// Display segment containing one physical line.
    pub(crate) fn segment_for_line(&self, line: Id<Line>) -> Option<&DisplaySegment> {
        let key = self.line_segments.get(&line)?;
        self.segments.get(key)
    }

    /// Display segment by local key.
    pub(crate) fn segment(&self, key: &SegmentKey) -> Option<&DisplaySegment> {
        self.segments.get(key)
    }

    /// All display segments in key order.
    pub(crate) fn segments(&self) -> impl Iterator<Item = &DisplaySegment> {
        self.segments.values()
    }

    /// Representative physical line of a segment key.
    pub(crate) fn representative(&self, key: &SegmentKey) -> Option<Id<Line>> {
        self.segments.get(key).map(|segment| segment.representative)
    }

    /// Resource and symbol errors of the last build.
    pub(crate) fn errors(&self) -> &[MergeError] {
        &self.errors
    }
}

/// Port of one line endpoint; the line is known to exist in `world`.
fn line_endpoint_port(world: &World, line: Id<Line>, from: bool) -> ElementPortRef {
    let instance = world
        .data
        .lines
        .get(line.index())
        .expect("the line was iterated from the world");
    if from {
        instance.from_port
    } else {
        instance.to_port
    }
}

/// Disjoint-set forest over port-group vertices.
struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(len: usize) -> UnionFind {
        UnionFind {
            parent: (0..len).collect(),
        }
    }

    fn find(&mut self, mut index: usize) -> usize {
        let mut root = index;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        while self.parent[index] != index {
            let next = self.parent[index];
            self.parent[index] = root;
            index = next;
        }
        root
    }

    fn union(&mut self, a: usize, b: usize) {
        let a = self.find(a);
        let b = self.find(b);
        if a != b {
            if a < b {
                self.parent[b] = a;
            } else {
                self.parent[a] = b;
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn empty_test_merge() -> &'static MergeView {
    static EMPTY: std::sync::OnceLock<MergeView> = std::sync::OnceLock::new();
    EMPTY.get_or_init(MergeView::new)
}
