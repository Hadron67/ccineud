//! Document-level element-to-model bindings.
//!
//! [`ResourceBindings`] is derived data owned by each client document. It is
//! built from that document's [`BehaviorPack`] and the current
//! [`ResourcePack`] whenever the document is created or the resource pack is
//! replaced; it is never cached across documents, never stored in a
//! [`crate::world::World`], a save or the protocol, and never constructed by
//! resource pack loading.
//!
//! For every element definition the bindings resolve the definition's stable
//! key in the resource pack's `element_meta` table, follow its optional
//! `one_line_model` and `model` references, and check structural and parameter
//! compatibility:
//!
//! * a single-line model must have as many `ports` as the element has external
//!   ports and its `port_group` must have one entry per external port;
//! * a 3D model must have as many `external_ports` as the element has external
//!   ports and as many `waypoint_ports` as the element declares waypoints;
//! * every parameter declared by the model must exist in the element definition
//!   with the same name and static type (order may differ; extra element
//!   parameters are allowed).
//!
//! A successful binding stores the resolved model slot and a `Vec<u32>` mapping
//! model parameter index to element parameter index. A failed binding stores
//! the reason; other element definitions are unaffected.

use crate::registry::element::ElementDef;
use crate::registry::model::Model3DDef;
use crate::registry::symbol::OneLineModelDef;
use crate::registry::{BehaviorPack, RegistryId, ResourcePack};

/// Bindings of all element definitions of one behavior pack to one resource
/// pack.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResourceBindings {
    /// One entry per element definition slot, in the same order.
    elements: Vec<ElementBinding>,
}

/// Binding result of one element definition.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementBinding {
    /// Resolved single-line model slot, when the element references one that
    /// exists in the pack.
    pub one_line_model: Option<RegistryId<OneLineModelDef>>,
    /// Model parameter index to element parameter index mapping for the
    /// single-line model; empty when the binding failed.
    pub one_line_params: Vec<u32>,
    /// Why the single-line binding failed, if it did.
    pub one_line_error: Option<Box<str>>,
    /// Resolved 3D model slot, when the element references one that exists.
    pub model: Option<RegistryId<Model3DDef>>,
    /// Model parameter index to element parameter index mapping for the 3D
    /// model; empty when the binding failed.
    pub model_params: Vec<u32>,
    /// Why the 3D binding failed, if it did.
    pub model_error: Option<Box<str>>,
}

impl ResourceBindings {
    /// Builds bindings for every element definition of `behavior` against
    /// `resources`.
    pub fn new(behavior: &BehaviorPack, resources: &ResourcePack) -> ResourceBindings {
        let mut elements = Vec::with_capacity(behavior.element_def.len());
        for (id, definition) in behavior.element_def.iter() {
            let key = behavior.element_def.key_of(id).unwrap_or("");
            let meta = resources.element_meta.resolve(key);
            let (one_line_model, one_line_params, one_line_error) = match meta {
                Some(meta) => bind_one_line(
                    definition,
                    meta.one_line_model.as_ref().map(|key| key.as_str()),
                    resources,
                ),
                None => (None, Vec::new(), Some(Box::from("no single-line model"))),
            };
            let (model, model_params, model_error) = match meta {
                Some(meta) => bind_model(
                    definition,
                    meta.model.as_ref().map(|key| key.as_str()),
                    resources,
                ),
                None => (None, Vec::new(), Some(Box::from("no 3D model"))),
            };
            elements.push(ElementBinding {
                one_line_model,
                one_line_params,
                one_line_error,
                model,
                model_params,
                model_error,
            });
        }
        ResourceBindings { elements }
    }

    /// Binding of one element definition, by its slot in the behavior pack.
    pub fn element(&self, id: RegistryId<ElementDef>) -> Option<&ElementBinding> {
        self.elements.get(id.index() as usize)
    }

    /// Number of element bindings.
    pub fn len(&self) -> usize {
        self.elements.len()
    }

    /// Whether there are no element definitions.
    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }
}

fn param_map(
    model_params: &[crate::registry::model::ModelParam],
    definition: &ElementDef,
) -> Result<Vec<u32>, Box<str>> {
    let mut mapping = Vec::with_capacity(model_params.len());
    for parameter in model_params {
        let Some(index) = definition
            .params
            .iter()
            .position(|candidate| candidate.name.as_str() == parameter.name.as_str())
        else {
            return Err(format!(
                "model parameter `{}` is not declared by the element definition",
                parameter.name.as_str()
            )
            .into_boxed_str());
        };
        let candidate = &definition.params[index];
        if candidate.typ != parameter.typ {
            return Err(format!(
                "model parameter `{}` has type {:?}, element definition declares {:?}",
                parameter.name.as_str(),
                parameter.typ,
                candidate.typ
            )
            .into_boxed_str());
        }
        mapping.push(u32::try_from(index).map_err(|_| Box::from("too many element parameters"))?);
    }
    Ok(mapping)
}

fn bind_one_line(
    definition: &ElementDef,
    key: Option<&str>,
    resources: &ResourcePack,
) -> (
    Option<RegistryId<OneLineModelDef>>,
    Vec<u32>,
    Option<Box<str>>,
) {
    let Some(key) = key else {
        return (None, Vec::new(), Some(Box::from("no single-line model")));
    };
    let Some(id) = resources.one_line_model.find(key) else {
        return (
            None,
            Vec::new(),
            Some(
                format!("single-line model `{key}` is missing from the resource pack")
                    .into_boxed_str(),
            ),
        );
    };
    let model = resources
        .one_line_model
        .get(id)
        .expect("found slot resolves");
    let error = if model.ports.len() != definition.ports.len() {
        Some(
            format!(
                "single-line model `{key}` has {} ports for {} external ports",
                model.ports.len(),
                definition.ports.len()
            )
            .into_boxed_str(),
        )
    } else if model.port_group.len() != definition.ports.len() {
        Some(
            format!(
                "single-line model `{key}` maps {} port groups for {} external ports",
                model.port_group.len(),
                definition.ports.len()
            )
            .into_boxed_str(),
        )
    } else {
        None
    };
    if error.is_some() {
        return (Some(id), Vec::new(), error);
    }
    match param_map(&model.params, definition) {
        Ok(mapping) => (Some(id), mapping, None),
        Err(error) => (Some(id), Vec::new(), Some(error)),
    }
}

fn bind_model(
    definition: &ElementDef,
    key: Option<&str>,
    resources: &ResourcePack,
) -> (Option<RegistryId<Model3DDef>>, Vec<u32>, Option<Box<str>>) {
    let Some(key) = key else {
        return (None, Vec::new(), Some(Box::from("no 3D model")));
    };
    let Some(id) = resources.model.find(key) else {
        return (
            None,
            Vec::new(),
            Some(format!("3D model `{key}` is missing from the resource pack").into_boxed_str()),
        );
    };
    let model = resources.model.get(id).expect("found slot resolves");
    let error = if model.external_ports.len() != definition.ports.len() {
        Some(
            format!(
                "3D model `{key}` has {} external ports for {} external ports",
                model.external_ports.len(),
                definition.ports.len()
            )
            .into_boxed_str(),
        )
    } else if model.waypoint_ports.len() != definition.waypoint_count as usize {
        Some(
            format!(
                "3D model `{key}` has {} waypoints for {} declared waypoints",
                model.waypoint_ports.len(),
                definition.waypoint_count
            )
            .into_boxed_str(),
        )
    } else {
        None
    };
    if error.is_some() {
        return (Some(id), Vec::new(), error);
    }
    match param_map(&model.params, definition) {
        Ok(mapping) => (Some(id), mapping, None),
        Err(error) => (Some(id), Vec::new(), Some(error)),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
    use ccineud_util::math::{Rect, Vec2};
    use ccineud_util::str::Str;

    use super::ResourceBindings;
    use crate::expression::{Type, Value};
    use crate::math::{BoundingBox, Vec3};
    use crate::registry::element::{ElementDef, ElementMeta, InternalNet, PortDef};
    use crate::registry::model::{Model3DDef, ModelParam, ModelPortId};
    use crate::registry::param::ParamDef;
    use crate::registry::symbol::{OneLineModelDef, PortGroupDef, SymbolPort};
    use crate::registry::tag::TagSet;
    use crate::registry::{
        BehaviorPack, ContentHash, L10nKey, RegistryKey, ResourcePack, SCHEMA_VERSION,
    };

    fn param(name: &'static str, typ: Type) -> ParamDef {
        ParamDef {
            name: Str::Static(name),
            display_name: RegistryKey::<L10nKey>::from_lit("l10n.param"),
            typ,
            default: match typ {
                Type::F64 => Value::F64(0.0),
                Type::I32 => Value::I32(0),
                Type::U32 => Value::U32(0),
                Type::Bool => Value::Bool(false),
                Type::Text => Value::Text(Box::from("")),
                Type::Matrix { rows, cols } => Value::Matrix {
                    rows,
                    cols,
                    data: vec![0.0; usize::from(rows) * usize::from(cols)],
                },
            },
            min: None,
            max: None,
            unit: None,
        }
    }

    fn element(port_count: usize, waypoint_count: u32, params: Vec<ParamDef>) -> ElementDef {
        ElementDef {
            bounding_box: BoundingBox {
                lower: Vec3::new(-0.1, -0.1, -0.1),
                upper: Vec3::new(0.1, 0.1, 0.1),
            },
            tags: TagSet::default(),
            ports: (0..port_count)
                .map(|index| PortDef {
                    nets: HashSet::from([InternalNet::new(index as u16)]),
                })
                .collect(),
            waypoint_count,
            primitives: Vec::new(),
            params,
            outputs: Vec::new(),
        }
    }

    fn one_line(params: Vec<ModelParam>, ports: usize) -> OneLineModelDef {
        OneLineModelDef {
            drawing: ccineud_resources::shape::SymbolShape::default(),
            labels: Vec::new(),
            ports: (0..ports)
                .map(|index| SymbolPort {
                    pos: Vec2::new(index as f32, 0.0),
                    direction: Vec2::new(1.0, 0.0),
                })
                .collect(),
            bounds: Rect::from_corners(Vec2::new(0.0, 0.0), Vec2::new(1.0, 1.0)),
            params,
            port_group: (0..ports).map(|index| index as u16).collect(),
            port_group_def: (0..ports)
                .map(|index| PortGroupDef {
                    merge_group: index as u16,
                    main_port: index as u16,
                })
                .collect(),
        }
    }

    fn model(params: Vec<ModelParam>, ports: usize, waypoints: usize) -> Model3DDef {
        Model3DDef {
            geometry: ccineud_resources::geometry::ModelGeometry::default(),
            port_defs: Vec::new(),
            external_ports: (0..ports)
                .map(|index| ModelPortId::new(index as u16))
                .collect(),
            waypoint_ports: (0..waypoints)
                .map(|index| {
                    (
                        ModelPortId::new(index as u16),
                        ModelPortId::new(index as u16),
                    )
                })
                .collect(),
            params,
            bounds: BoundingBox {
                lower: Vec3::ZERO,
                upper: Vec3::new(1.0, 1.0, 1.0),
            },
        }
    }

    fn meta(key: &str, one_line: bool, model: bool) -> ElementMeta {
        ElementMeta {
            name: RegistryId::new(0),
            desc: RegistryId::new(0),
            one_line_model: one_line.then(|| RegistryKey::from_str(key)),
            model: model.then(|| RegistryKey::from_str(key)),
        }
    }

    fn packs(
        elements: Vec<(&str, ElementDef, ElementMeta)>,
        one_line: Vec<(&str, OneLineModelDef)>,
        models: Vec<(&str, Model3DDef)>,
    ) -> (BehaviorPack, ResourcePack) {
        let mut element_builder = RegistryBuilder::new();
        let mut meta_builder = RegistryBuilder::new();
        for (key, definition, metadata) in elements {
            element_builder.add(key, definition);
            meta_builder.add(key, metadata);
        }
        let mut one_line_builder = RegistryBuilder::new();
        for (key, value) in one_line {
            one_line_builder.add(key, value);
        }
        let mut model_builder = RegistryBuilder::new();
        for (key, value) in models {
            model_builder.add(key, value);
        }
        let behavior = BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: Default::default(),
            map_preset: Registry::default(),
            default_preset: None,
            element_def: element_builder.finish().expect("unique element keys"),
            line_def: Registry::default(),
        };
        let resources = ResourcePack {
            l10n: Registry::default(),
            element_meta: meta_builder.finish().expect("unique meta keys"),
            one_line_model: one_line_builder.finish().expect("unique one-line keys"),
            model: model_builder.finish().expect("unique model keys"),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        };
        (behavior, resources)
    }

    #[test]
    fn model_parameter_order_may_differ_from_the_element_order() {
        let (behavior, resources) = packs(
            vec![(
                "element.test",
                element(1, 0, vec![param("a", Type::I32), param("b", Type::F64)]),
                meta("element.test", true, true),
            )],
            vec![(
                "element.test",
                one_line(
                    vec![
                        ModelParam {
                            name: Str::Static("b"),
                            typ: Type::F64,
                        },
                        ModelParam {
                            name: Str::Static("a"),
                            typ: Type::I32,
                        },
                    ],
                    1,
                ),
            )],
            vec![(
                "element.test",
                model(
                    vec![
                        ModelParam {
                            name: Str::Static("b"),
                            typ: Type::F64,
                        },
                        ModelParam {
                            name: Str::Static("a"),
                            typ: Type::I32,
                        },
                    ],
                    1,
                    0,
                ),
            )],
        );
        let bindings = ResourceBindings::new(&behavior, &resources);
        let id = behavior.element_def.find("element.test").expect("element");
        let binding = bindings.element(id).expect("binding");
        assert_eq!(binding.one_line_error, None);
        assert_eq!(binding.one_line_params, vec![1, 0]);
        assert_eq!(binding.model_error, None);
        assert_eq!(binding.model_params, vec![1, 0]);
    }

    #[test]
    fn incompatible_parameters_and_counts_fail_only_that_element() {
        let (behavior, resources) = packs(
            vec![
                (
                    "element.good",
                    element(1, 0, vec![param("a", Type::F64)]),
                    meta("element.good", true, true),
                ),
                (
                    "element.bad",
                    element(2, 1, vec![param("a", Type::Bool)]),
                    meta("element.bad", true, true),
                ),
                (
                    "element.none",
                    element(1, 0, vec![]),
                    meta("element.none", false, false),
                ),
            ],
            vec![
                (
                    "element.good",
                    one_line(
                        vec![ModelParam {
                            name: Str::Static("a"),
                            typ: Type::F64,
                        }],
                        1,
                    ),
                ),
                (
                    "element.bad",
                    one_line(
                        vec![ModelParam {
                            name: Str::Static("a"),
                            typ: Type::F64,
                        }],
                        1,
                    ),
                ),
            ],
            vec![
                ("element.good", model(vec![], 1, 0)),
                ("element.bad", model(vec![], 2, 2)),
            ],
        );
        let bindings = ResourceBindings::new(&behavior, &resources);
        let good = bindings
            .element(behavior.element_def.find("element.good").unwrap())
            .unwrap();
        assert!(good.one_line_error.is_none());
        assert!(good.model_error.is_none());
        let bad = bindings
            .element(behavior.element_def.find("element.bad").unwrap())
            .unwrap();
        assert!(bad.one_line_error.is_some());
        assert!(bad.model_error.is_some());
        let none = bindings
            .element(behavior.element_def.find("element.none").unwrap())
            .unwrap();
        assert!(none.one_line_error.is_some());
        assert!(none.model_error.is_some());
    }
}
