//! Handwritten record loading for node trees.
//!
//! Content loaders read a record node field by field with explicit code
//! instead of a generic decoder. [`record`] expands the record field
//! bookkeeping: it rejects duplicate and unknown fields at the offending field
//! node, requires every field without a default at the record node, evaluates
//! fields in declaration order independent of their written order, and prefixes
//! nested failures with the field path while keeping the source location.

macro_rules! __record_field {
    ($origin:expr, $fields:expr, $name:ident => |$field:ident| $load:expr) => {{
        match $fields
            .iter()
            .find(|(key, _)| key.as_ref() == stringify!($name))
        {
            Some((_, cursor)) => {
                let result: ::core::result::Result<_, ::ccineud_resources::error::PackError> =
                    (|| -> ::core::result::Result<_, ::ccineud_resources::error::PackError> {
                        let $field = cursor;
                        $load
                    })();
                result.map_err(|mut error| {
                    let message = format!("field `{}`: {}", stringify!($name), error.message);
                    if error.location.is_none() {
                        let mut located = cursor.error("");
                        located.message = message.into_boxed_str();
                        if !error.chain.is_empty() {
                            located.chain = error.chain;
                        }
                        located
                    } else {
                        error.message = message.into_boxed_str();
                        error
                    }
                })
            }
            None => ::core::result::Result::Err(
                $origin.error(format!("missing field `{}`", stringify!($name))),
            ),
        }
    }};
    ($origin:expr, $fields:expr, $name:ident = $default:expr => |$field:ident| $load:expr) => {{
        match $fields
            .iter()
            .find(|(key, _)| key.as_ref() == stringify!($name))
        {
            Some((_, cursor)) => {
                let result: ::core::result::Result<_, ::ccineud_resources::error::PackError> =
                    (|| -> ::core::result::Result<_, ::ccineud_resources::error::PackError> {
                        let $field = cursor;
                        $load
                    })();
                result.map_err(|mut error| {
                    let message = format!("field `{}`: {}", stringify!($name), error.message);
                    if error.location.is_none() {
                        let mut located = cursor.error("");
                        located.message = message.into_boxed_str();
                        if !error.chain.is_empty() {
                            located.chain = error.chain;
                        }
                        located
                    } else {
                        error.message = message.into_boxed_str();
                        error
                    }
                })
            }
            None => ::core::result::Result::Ok($default),
        }
    }};
}

macro_rules! record {
    ($origin:expr, $fields:expr, {
        $($name:ident $(= $default:expr)? => |$field:ident| $load:expr),* $(,)?
    }) => {{
        let __origin = $origin;
        let __fields = $fields;
        let __fields = &__fields[..];
        for __left in 0..__fields.len() {
            for __right in (__left + 1)..__fields.len() {
                if __fields[__left].0 == __fields[__right].0 {
                    return ::core::result::Result::Err(__fields[__right].1.error(format!(
                        "duplicate field `{}`",
                        __fields[__right].0
                    )));
                }
            }
        }
        for (__key, __cursor) in __fields.iter() {
            if !matches!(__key.as_ref(), $(stringify!($name))|*) {
                return ::core::result::Result::Err(
                    __cursor.error(format!("unknown field `{}`", __key)),
                );
            }
        }
        $(
            let $name = __record_field!(
                __origin,
                __fields,
                $name $(= $default)? => |$field| $load
            )?;
        )*
        ($($name,)*)
    }};
}
