use std::sync::Mutex;

use ccineud_codec::binary::{BinaryDecode, BinaryEncode, BinaryEncoder};
use ccineud_codec::{Decode, Decoder, Encoder, Error as CodecError, ErrorKind};
use ccineud_codec_macros::{
    Computed as DeriveComputed, Decode as DeriveDecode, Encode as DeriveEncode,
};

#[derive(Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveComputed)]
struct Sum {
    a: u32,
    b: u32,
    #[codec(computed = Ok(a + b))]
    total: u32,
}

#[derive(Debug, PartialEq, DeriveDecode, DeriveComputed)]
#[codec(check = Self::check(&self))]
struct Checked {
    a: u32,
    b: u32,
    #[codec(computed = Ok(a + b))]
    total: u32,
}

impl Checked {
    fn check(value: &Checked) -> Result<(), &'static str> {
        if value.total != value.a + value.b {
            Err("check observed an uncomputed field")
        } else if value.a == 0 {
            Err("zero left operand")
        } else {
            Ok(())
        }
    }
}

type Log = Mutex<Vec<&'static str>>;

#[derive(Debug, PartialEq, DeriveComputed)]
struct Ordered {
    a: u32,
    #[codec(computed = |log: &Log| {
        log.lock().unwrap().push("first");
        Ok(a + 1)
    })]
    first: u32,
    #[codec(computed = |log: &Log| {
        log.lock().unwrap().push("second");
        Ok(a + 2)
    })]
    second: u32,
}

impl Ordered {
    fn finish(a: u32, log: &Log) -> Result<Ordered, Box<str>> {
        Ordered::compute_fields(a, log)
    }
}

#[derive(Debug, PartialEq, DeriveComputed)]
struct Failing {
    a: u32,
    #[codec(computed = |log: &Log| {
        log.lock().unwrap().push("first");
        Err("first failed".into())
    })]
    first: u32,
    #[codec(computed = |log: &Log| {
        log.lock().unwrap().push("second");
        Ok(a)
    })]
    second: u32,
}

impl Failing {
    fn finish(a: u32, log: &Log) -> Result<Failing, Box<str>> {
        Failing::compute_fields(a, log)
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
enum Value {
    U32(u32),
    U64(u64),
    Bool(bool),
    Text(String),
    Record(Vec<(String, Value)>),
    Seq(Vec<Value>),
}

enum Frame {
    Record {
        entries: Vec<(String, Value)>,
        used: Vec<bool>,
    },
    Seq {
        items: Vec<Value>,
        next: usize,
    },
}

struct StructuredDecoder {
    current: Option<Value>,
    frames: Vec<Frame>,
}

impl StructuredDecoder {
    fn new(root: Value) -> StructuredDecoder {
        StructuredDecoder {
            current: Some(root),
            frames: Vec::new(),
        }
    }

    fn take_value(&mut self) -> Result<Value, CodecError<()>> {
        if let Some(Frame::Seq { items, next }) = self.frames.last_mut() {
            if *next >= items.len() {
                return Err(CodecError::protocol("sequence ended"));
            }
            let value = items[*next].clone();
            *next += 1;
            return Ok(value);
        }
        self.current
            .take()
            .ok_or_else(|| CodecError::protocol("no value is pending"))
    }
}

impl Decoder for StructuredDecoder {
    type Source = ();

    fn begin_struct(&mut self, _name: &str) -> Result<(), CodecError<()>> {
        match self.take_value()? {
            Value::Record(entries) => {
                let used = vec![false; entries.len()];
                self.frames.push(Frame::Record { entries, used });
                Ok(())
            }
            _ => Err(CodecError::invalid("expected a record")),
        }
    }

    fn field(&mut self, name: &str) -> Result<bool, CodecError<()>> {
        let Some(Frame::Record { entries, used }) = self.frames.last_mut() else {
            return Err(CodecError::protocol("field outside a record"));
        };
        let Some(index) = entries
            .iter()
            .enumerate()
            .position(|(index, (key, _))| key == name && !used[index])
        else {
            return Ok(false);
        };
        used[index] = true;
        self.current = Some(entries[index].1.clone());
        Ok(true)
    }

    fn end_struct(&mut self) -> Result<(), CodecError<()>> {
        let Some(Frame::Record { entries, used }) = self.frames.last() else {
            return Err(CodecError::protocol("end_struct outside a record"));
        };
        if self.current.is_some() {
            return Err(CodecError::protocol("a field value was not consumed"));
        }
        if let Some((index, _)) = used.iter().enumerate().find(|(_, used)| !**used) {
            let name = &entries[index].0;
            return Err(CodecError::invalid(format!("unknown field `{name}`")));
        }
        self.frames.pop();
        Ok(())
    }

    fn begin_seq(&mut self) -> Result<usize, CodecError<()>> {
        match self.take_value()? {
            Value::Seq(items) => {
                let len = items.len();
                self.frames.push(Frame::Seq { items, next: 0 });
                Ok(len)
            }
            _ => Err(CodecError::invalid("expected a sequence")),
        }
    }

    fn end_seq(&mut self) -> Result<(), CodecError<()>> {
        let Some(Frame::Seq { items, next }) = self.frames.last() else {
            return Err(CodecError::protocol("end_seq outside a sequence"));
        };
        if *next != items.len() {
            return Err(CodecError::protocol("sequence ended early"));
        }
        self.frames.pop();
        Ok(())
    }

    fn begin_enum(&mut self, _name: &str) -> Result<(), CodecError<()>> {
        Err(CodecError::unsupported("enums are not used in these tests"))
    }

    fn variant(&mut self, _name: &str) -> Result<Option<u32>, CodecError<()>> {
        Err(CodecError::unsupported("enums are not used in these tests"))
    }

    fn end_enum(&mut self) -> Result<(), CodecError<()>> {
        Err(CodecError::unsupported("enums are not used in these tests"))
    }

    fn bool(&mut self) -> Result<bool, CodecError<()>> {
        match self.take_value()? {
            Value::Bool(value) => Ok(value),
            _ => Err(CodecError::invalid("expected a boolean")),
        }
    }

    fn i8(&mut self) -> Result<i8, CodecError<()>> {
        Err(CodecError::unsupported("i8 is not used"))
    }

    fn i16(&mut self) -> Result<i16, CodecError<()>> {
        Err(CodecError::unsupported("i16 is not used"))
    }

    fn i32(&mut self) -> Result<i32, CodecError<()>> {
        Err(CodecError::unsupported("i32 is not used"))
    }

    fn i64(&mut self) -> Result<i64, CodecError<()>> {
        Err(CodecError::unsupported("i64 is not used"))
    }

    fn u8(&mut self) -> Result<u8, CodecError<()>> {
        Err(CodecError::unsupported("u8 is not used"))
    }

    fn u16(&mut self) -> Result<u16, CodecError<()>> {
        Err(CodecError::unsupported("u16 is not used"))
    }

    fn u32(&mut self) -> Result<u32, CodecError<()>> {
        match self.take_value()? {
            Value::U32(value) => Ok(value),
            _ => Err(CodecError::invalid("expected a u32")),
        }
    }

    fn u64(&mut self) -> Result<u64, CodecError<()>> {
        match self.take_value()? {
            Value::U64(value) => Ok(value),
            _ => Err(CodecError::invalid("expected a u64")),
        }
    }

    fn f32(&mut self) -> Result<f32, CodecError<()>> {
        Err(CodecError::unsupported("f32 is not used"))
    }

    fn f64(&mut self) -> Result<f64, CodecError<()>> {
        Err(CodecError::unsupported("f64 is not used"))
    }

    fn str(&mut self) -> Result<String, CodecError<()>> {
        match self.take_value()? {
            Value::Text(value) => Ok(value),
            _ => Err(CodecError::invalid("expected a string")),
        }
    }

    fn bytes(&mut self) -> Result<Vec<u8>, CodecError<()>> {
        Err(CodecError::unsupported("bytes are not used"))
    }
}

fn record(entries: Vec<(&str, Value)>) -> Value {
    Value::Record(
        entries
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn sum_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = BinaryEncoder::new(&mut bytes);
    encoder.begin_struct("Sum").unwrap();
    encoder.field("a").unwrap();
    encoder.u32(2).unwrap();
    encoder.field("b").unwrap();
    encoder.u32(3).unwrap();
    encoder.end_struct().unwrap();
    bytes
}

#[test]
fn computed_fields_are_neither_declared_nor_written() {
    let value = Sum {
        a: 2,
        b: 3,
        total: 5,
    };
    let bytes = value.to_bytes().unwrap();
    assert_eq!(bytes, sum_bytes());
}

#[test]
fn computed_fields_are_computed_after_decoding_and_read_from_no_input() {
    let decoded = Sum::from_bytes(&sum_bytes()).unwrap();
    assert_eq!(
        decoded,
        Sum {
            a: 2,
            b: 3,
            total: 5
        }
    );

    let mut decoder =
        StructuredDecoder::new(record(vec![("b", Value::U32(3)), ("a", Value::U32(2))]));
    let decoded = Sum::decode(&mut decoder, &mut ()).unwrap();
    assert_eq!(decoded.total, 5);

    let mut decoder = StructuredDecoder::new(record(vec![
        ("a", Value::U32(2)),
        ("b", Value::U32(3)),
        ("total", Value::U32(99)),
    ]));
    let error = Sum::decode(&mut decoder, &mut ()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Invalid);
    assert!(
        error.message().contains("unknown field `total`"),
        "{}",
        error.message()
    );
}

#[test]
fn check_runs_after_all_computed_fields() {
    let mut decoder =
        StructuredDecoder::new(record(vec![("a", Value::U32(2)), ("b", Value::U32(3))]));
    let decoded = Checked::decode(&mut decoder, &mut ()).unwrap();
    assert_eq!(decoded.total, 5);

    let mut decoder =
        StructuredDecoder::new(record(vec![("a", Value::U32(0)), ("b", Value::U32(3))]));
    let error = Checked::decode(&mut decoder, &mut ()).unwrap_err();
    assert_eq!(error.message(), "zero left operand");
}

#[derive(Debug, PartialEq, DeriveDecode, DeriveComputed)]
struct LeadingComputed {
    #[codec(computed = Ok(base * 2))]
    doubled: u32,
    base: u32,
}

#[test]
fn computed_fields_may_precede_their_inputs() {
    let mut decoder = StructuredDecoder::new(record(vec![("base", Value::U32(21))]));
    let value = LeadingComputed::decode(&mut decoder, &mut ()).unwrap();
    assert_eq!(
        value,
        LeadingComputed {
            doubled: 42,
            base: 21
        }
    );

    let mut decoder = StructuredDecoder::new(record(vec![
        ("doubled", Value::U32(0)),
        ("base", Value::U32(21)),
    ]));
    let error = LeadingComputed::decode(&mut decoder, &mut ()).unwrap_err();
    assert!(error.message().contains("unknown field `doubled`"));
}

#[test]
fn computed_fields_evaluate_in_declaration_order_with_explicit_bindings() {
    let log = Log::new(Vec::new());
    let value = Ordered::finish(5, &log).unwrap();
    assert_eq!(
        value,
        Ordered {
            a: 5,
            first: 6,
            second: 7
        }
    );
    assert_eq!(*log.lock().unwrap(), ["first", "second"]);
}

#[test]
fn computed_errors_propagate_and_stop_later_fields() {
    let log = Log::new(Vec::new());
    let error = Failing::finish(5, &log).unwrap_err();
    assert_eq!(&*error, "first failed");
    assert_eq!(*log.lock().unwrap(), ["first"]);
}

#[test]
fn computed_sequences_fold_their_non_computed_fields() {
    #[derive(Debug, PartialEq, DeriveComputed)]
    struct Total {
        values: Vec<u32>,
        #[codec(computed = {
            let mut sum = 0u32;
            for value in values.iter().copied() {
                sum += value;
            }
            Ok(sum)
        })]
        total: u32,
    }
    let value = Total::compute_fields(vec![1, 2, 3]).unwrap();
    assert_eq!(value.total, 6);
}
