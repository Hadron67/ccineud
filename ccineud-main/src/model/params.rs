//! Parameter, state and dimension validation.

use ccineud_common::registry::{
    Dims, ElementDef, ParamSet, ParamType, ParamValue, StateSet, StateType, StateValue,
};

use crate::error::ErrorCode;

/// Validates a dimension vector against the definition: one entry per declared
/// dimension, every entry at least 1.
pub fn validate_dims(def: &ElementDef, dims: &Dims) -> Result<(), ErrorCode> {
    if dims.len() != def.dims.len() {
        return Err(ErrorCode::DIMS_INVALID);
    }
    if dims.0.iter().any(|value| *value == 0) {
        return Err(ErrorCode::DIMS_INVALID);
    }
    Ok(())
}

/// Validates a parameter set against the definition schema.
pub fn validate_params(def: &ElementDef, params: &ParamSet) -> Result<(), ErrorCode> {
    if params.len() != def.params.len() {
        return Err(ErrorCode::PARAM_COUNT);
    }
    for (value, schema) in params.values.iter().zip(def.params.iter()) {
        let ok_type = matches!(
            (accepts(schema.ty), value),
            (ParamType::Real, ParamValue::Real(_))
                | (ParamType::Int, ParamValue::Int(_))
                | (ParamType::Enum, ParamValue::Enum(_))
                | (ParamType::Table, ParamValue::Table(_))
                | (ParamType::Bool, ParamValue::Bool(_))
                | (ParamType::Text, ParamValue::Text(_))
        );
        if !ok_type {
            return Err(ErrorCode::PARAM_TYPE);
        }
        match value {
            ParamValue::Real(v) => {
                if !v.is_finite() {
                    return Err(ErrorCode::PARAM_NOT_FINITE);
                }
                if let Some(min) = schema.min {
                    if *v < min {
                        return Err(ErrorCode::PARAM_RANGE);
                    }
                }
                if let Some(max) = schema.max {
                    if *v > max {
                        return Err(ErrorCode::PARAM_RANGE);
                    }
                }
                if let Some(step) = schema.step {
                    if step > 0.0 {
                        let steps = (v - schema.min.unwrap_or(0.0)) / step;
                        if (steps - steps.round()).abs() > 1e-6 {
                            return Err(ErrorCode::PARAM_STEP);
                        }
                    }
                }
            }
            ParamValue::Int(v) => {
                let v = f64::from(*v);
                if schema.min.map(|min| v < min).unwrap_or(false)
                    || schema.max.map(|max| v > max).unwrap_or(false)
                {
                    return Err(ErrorCode::PARAM_RANGE);
                }
            }
            ParamValue::Enum(_) | ParamValue::Table(_) => {}
            ParamValue::Bool(_) => {}
            ParamValue::Text(text) => {
                if text.len() > 1 << 16 {
                    return Err(ErrorCode::PARAM_VALUE_INVALID);
                }
            }
        }
    }
    Ok(())
}

fn accepts(ty: ParamType) -> ParamType {
    ty
}

/// Validates a state set against the definition schema.
pub fn validate_states(def: &ElementDef, states: &StateSet) -> Result<(), ErrorCode> {
    if states.len() != def.states.len() {
        return Err(ErrorCode::STATE_TYPE_MISMATCH);
    }
    for (value, schema) in states.values.iter().zip(def.states.iter()) {
        let ok = matches!(
            (schema.ty, value),
            (StateType::Bool, StateValue::Bool(_))
                | (StateType::Int, StateValue::Int(_))
                | (StateType::Enum, StateValue::Enum(_))
                | (StateType::Real, StateValue::Real(_))
        );
        if !ok {
            return Err(ErrorCode::STATE_TYPE_MISMATCH);
        }
        if let StateValue::Real(v) = value {
            if !v.is_finite() {
                return Err(ErrorCode::STATE_OUT_OF_RANGE);
            }
        }
    }
    Ok(())
}

/// Validates a single state write.
pub fn validate_state_slot(
    def: &ElementDef,
    slot: u16,
    value: &StateValue,
) -> Result<(), ErrorCode> {
    let schema = def
        .states
        .get(slot as usize)
        .ok_or(ErrorCode::STATE_SLOT_OUT_OF_RANGE)?;
    let ok = matches!(
        (schema.ty, value),
        (StateType::Bool, StateValue::Bool(_))
            | (StateType::Int, StateValue::Int(_))
            | (StateType::Enum, StateValue::Enum(_))
            | (StateType::Real, StateValue::Real(_))
    );
    if !ok {
        return Err(ErrorCode::STATE_TYPE_MISMATCH);
    }
    if let StateValue::Real(v) = value {
        if !v.is_finite() {
            return Err(ErrorCode::STATE_OUT_OF_RANGE);
        }
    }
    Ok(())
}

/// Object name rule: 0–64 characters, no control characters.
pub fn validate_name(name: &str) -> Result<(), ErrorCode> {
    if name.chars().count() > 64 {
        return Err(ErrorCode::NAME_INVALID);
    }
    if name.chars().any(char::is_control) {
        return Err(ErrorCode::NAME_INVALID);
    }
    Ok(())
}

/// Rotation validity: a quarter-turn count (`0..=3`).
pub fn validate_rotation(rot: u8, allowed: bool) -> Result<(), ErrorCode> {
    if rot > 3 {
        return Err(ErrorCode::ROTATION_INVALID);
    }
    if rot != 0 && !allowed {
        return Err(ErrorCode::ROTATION_INVALID);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccineud_common::registry::{DimDef, Key, L10nKey, ParamDef};

    fn def() -> ElementDef {
        ElementDef {
            key: Key::new("test"),
            role: ccineud_common::registry::Role::Element,
            name_key: L10nKey::new("test"),
            tags: Default::default(),
            presets: Vec::new(),
            dims: vec![DimDef {
                key: Key::new("d"),
                default: 3,
            }],
            params: vec![ParamDef {
                key: L10nKey::new("p"),
                ty: ParamType::Real,
                unit: None,
                min: Some(0.0),
                max: Some(10.0),
                step: Some(1.0),
                undoable: true,
            }],
            states: Vec::new(),
            build: Default::default(),
            behaviors: Vec::new(),
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports: Vec::new(),
            metrics: Vec::new(),
            conductor_table: None,
            visuals: ccineud_common::registry::Visuals {
                symbol: ccineud_util::Id::new(0),
                map: None,
                ports: Vec::new(),
                map_ports: Vec::new(),
                size: (0, 0),
                audio: None,
            },
            place: ccineud_common::registry::PlaceRules {
                footprint: (1, 1),
                predicate: ccineud_common::registry::Predicate::Free,
                rotate: true,
            },
            anim: Vec::new(),
        }
    }

    #[test]
    fn dims_need_one_positive_entry_per_dimension() {
        let def = def();
        assert!(validate_dims(&def, &Dims::new(vec![3])).is_ok());
        assert_eq!(validate_dims(&def, &Dims::new(vec![])), Err(ErrorCode::DIMS_INVALID));
        assert_eq!(
            validate_dims(&def, &Dims::new(vec![0])),
            Err(ErrorCode::DIMS_INVALID)
        );
    }

    #[test]
    fn params_check_type_range_and_step() {
        let def = def();
        assert!(validate_params(&def, &ParamSet::from_values(vec![ParamValue::Real(2.0)])).is_ok());
        assert_eq!(
            validate_params(&def, &ParamSet::from_values(vec![ParamValue::Int(2)])),
            Err(ErrorCode::PARAM_TYPE)
        );
        assert_eq!(
            validate_params(&def, &ParamSet::from_values(vec![ParamValue::Real(20.0)])),
            Err(ErrorCode::PARAM_RANGE)
        );
        assert_eq!(
            validate_params(&def, &ParamSet::from_values(vec![ParamValue::Real(2.5)])),
            Err(ErrorCode::PARAM_STEP)
        );
    }

    #[test]
    fn names_and_rotations() {
        assert!(validate_name("").is_ok());
        assert!(validate_name("abc").is_ok());
        assert_eq!(validate_name(&"x".repeat(65)), Err(ErrorCode::NAME_INVALID));
        assert!(validate_name("a\tb").is_err());
        assert!(validate_rotation(3, true).is_ok());
        assert!(validate_rotation(4, true).is_err());
        assert!(validate_rotation(1, false).is_err());
    }
}
