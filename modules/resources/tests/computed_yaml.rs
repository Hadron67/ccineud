use ccineud_codec_macros::{Computed as DeriveComputed, Decode as DeriveDecode};

fn load<T: ccineud_codec::Decode<()>>(
    yaml: &str,
) -> Result<T, ccineud_resources::error::PackError> {
    let archive = ccineud_resources::zip::write_stored(&[("pack.yml", yaml.as_bytes())])
        .expect("test archive");
    ccineud_resources::load::<(), T>(&archive, ())
}

#[derive(Debug, PartialEq, DeriveDecode, DeriveComputed)]
struct Sum {
    a: u32,
    b: u32,
    #[codec(computed = Ok(a + b))]
    total: u32,
}

#[derive(Debug, PartialEq, DeriveDecode, DeriveComputed)]
struct Failing {
    a: u32,
    #[codec(computed = if a == 0 {
        Err("left operand is zero".into())
    } else {
        Ok(a)
    })]
    checked: u32,
}

#[derive(Debug, PartialEq, DeriveDecode, DeriveComputed)]
#[codec(check = Self::check(&self))]
struct Checked {
    a: u32,
    #[codec(computed = Ok(a * 2))]
    doubled: u32,
}

impl Checked {
    fn check(value: &Checked) -> Result<(), &'static str> {
        if value.a == 0 {
            Err("left operand must be positive")
        } else {
            Ok(())
        }
    }
}

#[test]
fn yaml_loading_computes_fields_and_rejects_their_names() {
    let value: Sum = load("a: 2\nb: 3\n").expect("computed from YAML");
    assert_eq!(
        value,
        Sum {
            a: 2,
            b: 3,
            total: 5
        }
    );

    let error = load::<Sum>("a: 2\nb: 3\ntotal: 99\n").expect_err("computed name is unknown");
    assert!(
        error.message.contains("unknown field `total`"),
        "{}",
        error.message
    );
    assert!(error.location.is_some());
}

#[test]
fn yaml_loading_reports_computed_and_check_errors_with_location() {
    let error = load::<Failing>("a: 0\n").expect_err("computed failure");
    assert!(
        error.message.contains("left operand is zero"),
        "{}",
        error.message
    );
    assert!(error.location.is_some());

    let error = load::<Checked>("a: 0\n").expect_err("check failure");
    assert!(
        error.message.contains("left operand must be positive"),
        "{}",
        error.message
    );
    assert!(error.location.is_some());
}
