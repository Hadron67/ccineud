use ccineud_resources::error::SourceSpan;
use ccineud_resources::node::{NodeArena, NodeId, NodeKind};
use ccineud_resources::yaml::parse;

fn parse_document(source: &str) -> (NodeArena, NodeId) {
    let mut arena = NodeArena::new();
    let root = parse(source, &mut arena).expect("source parses");
    (arena, root)
}

fn record_field<'a>(
    arena: &'a NodeArena,
    node: NodeId,
    key: &str,
) -> &'a ccineud_resources::node::NodeId {
    arena
        .records(node)
        .expect("records node")
        .iter()
        .find(|(name, _)| name.as_ref() == key)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("record field `{key}`"))
}

#[test]
fn parses_records_and_sequences_with_positions_and_field_order() {
    let source = "name: pack\nitems:\n  - one\n  - two\n";
    let (arena, root) = parse_document(source);

    assert_eq!(arena.kind(root), NodeKind::Records);
    assert_eq!(
        arena.span(root),
        SourceSpan {
            start: 0,
            length: 33
        }
    );
    let fields = arena.records(root).expect("root is a record");
    let keys: Vec<&str> = fields.iter().map(|(key, _)| key.as_ref()).collect();
    assert_eq!(keys, ["name", "items"]);

    let name = record_field(&arena, root, "name");
    assert_eq!(arena.kind(*name), NodeKind::Str);
    assert_eq!(arena.string(*name).unwrap(), "pack");
    assert_eq!(
        arena.span(*name),
        SourceSpan {
            start: 6,
            length: 4
        }
    );

    let items = record_field(&arena, root, "items");
    assert_eq!(arena.kind(*items), NodeKind::Seq);
    assert_eq!(
        arena.span(*items),
        SourceSpan {
            start: 20,
            length: 13
        }
    );
    let children = arena.sequence(*items).expect("items is a sequence");
    assert_eq!(children.len(), 2);
    assert_eq!(arena.string(children[0]).unwrap(), "one");
    assert_eq!(arena.string(children[1]).unwrap(), "two");
    assert_eq!(
        arena.span(children[0]),
        SourceSpan {
            start: 22,
            length: 3
        }
    );
    assert_eq!(
        arena.span(children[1]),
        SourceSpan {
            start: 30,
            length: 3
        }
    );
}

fn parse_scalar(source: &str) -> (NodeArena, NodeId) {
    parse_document(source)
}

fn parse_error(source: &str) -> ccineud_resources::error::ParseError {
    let mut arena = NodeArena::new();
    parse(source, &mut arena).expect_err("source must fail to parse")
}

#[test]
fn resolves_exact_scalar_kinds_and_boundaries() {
    let cases: &[(&str, NodeKind)] = &[
        ("~", NodeKind::Null),
        ("null", NodeKind::Null),
        ("Null", NodeKind::Null),
        ("NULL", NodeKind::Null),
        ("true", NodeKind::Bool),
        ("True", NodeKind::Bool),
        ("TRUE", NodeKind::Bool),
        ("false", NodeKind::Bool),
        ("False", NodeKind::Bool),
        ("FALSE", NodeKind::Bool),
        ("0", NodeKind::U32),
        ("+7", NodeKind::U32),
        ("-0", NodeKind::U32),
        ("4294967295", NodeKind::U32),
        ("4294967296", NodeKind::U64),
        ("18446744073709551615", NodeKind::U64),
        ("-1", NodeKind::I64),
        ("-9223372036854775808", NodeKind::I64),
        ("0xffffffff", NodeKind::U32),
        ("0x100000000", NodeKind::U64),
        ("0o17", NodeKind::U32),
        ("1.0", NodeKind::F64),
        (".5", NodeKind::F64),
        ("5.", NodeKind::F64),
        ("1e3", NodeKind::F64),
        ("1.2e-3", NodeKind::F64),
        (".inf", NodeKind::F64),
        ("-.Inf", NodeKind::F64),
        ("+.INF", NodeKind::F64),
        (".nan", NodeKind::F64),
        (".NaN", NodeKind::F64),
        (".NAN", NodeKind::F64),
        ("hello", NodeKind::Str),
        ("1_000", NodeKind::Str),
        ("0o8", NodeKind::Str),
        ("0x", NodeKind::Str),
        ("0b101", NodeKind::Str),
        ("-0x10", NodeKind::Str),
        ("1e", NodeKind::Str),
        ("nan", NodeKind::Str),
        ("yes", NodeKind::Str),
        ("off", NodeKind::Str),
        ("2012-01-01", NodeKind::Str),
        ("12:30", NodeKind::Str),
        ("'123'", NodeKind::Str),
        ("\"true\"", NodeKind::Str),
        ("'~'", NodeKind::Str),
    ];
    for &(source, kind) in cases {
        let (arena, root) = parse_scalar(source);
        assert_eq!(arena.kind(root), kind, "kind for {source:?}");
        assert_eq!(
            arena.span(root),
            SourceSpan {
                start: 0,
                length: source.len()
            },
            "span for {source:?}"
        );
    }

    let (arena, root) = parse_scalar("0");
    assert_eq!(arena.u32(root).unwrap(), 0);
    let (arena, root) = parse_scalar("+7");
    assert_eq!(arena.u32(root).unwrap(), 7);
    let (arena, root) = parse_scalar("-0");
    assert_eq!(arena.u32(root).unwrap(), 0);
    let (arena, root) = parse_scalar("4294967295");
    assert_eq!(arena.u32(root).unwrap(), u32::MAX);
    let (arena, root) = parse_scalar("4294967296");
    assert_eq!(arena.u64(root).unwrap(), 4_294_967_296);
    let (arena, root) = parse_scalar("18446744073709551615");
    assert_eq!(arena.u64(root).unwrap(), u64::MAX);
    assert!(arena.i64(root).is_err());
    let (arena, root) = parse_scalar("-1");
    assert_eq!(arena.i64(root).unwrap(), -1);
    let (arena, root) = parse_scalar("-9223372036854775808");
    assert_eq!(arena.i64(root).unwrap(), i64::MIN);
    let (arena, root) = parse_scalar("0xffffffff");
    assert_eq!(arena.u32(root).unwrap(), u32::MAX);
    let (arena, root) = parse_scalar("0x100000000");
    assert_eq!(arena.u64(root).unwrap(), 4_294_967_296);
    let (arena, root) = parse_scalar("0o17");
    assert_eq!(arena.u32(root).unwrap(), 15);
    let (arena, root) = parse_scalar("true");
    assert!(arena.bool(root).unwrap());
    let (arena, root) = parse_scalar("false");
    assert!(!arena.bool(root).unwrap());
    let (arena, root) = parse_scalar(".inf");
    assert!(arena.f64(root).unwrap().is_infinite());
    let (arena, root) = parse_scalar("-.Inf");
    assert!(arena.f64(root).unwrap().is_sign_negative());
    let (arena, root) = parse_scalar(".nan");
    assert!(arena.f64(root).unwrap().is_nan());
    let (arena, root) = parse_scalar("~");
    assert_eq!(arena.kind(root), NodeKind::Null);
    let (arena, root) = parse_scalar("'123'");
    assert_eq!(arena.string(root).unwrap(), "123");
}

#[test]
fn rejects_inexact_and_out_of_range_scalars_with_position() {
    for source in ["18446744073709551616", "-9223372036854775809"] {
        let error = parse_error(source);
        assert_eq!(error.offset, 0, "offset for {source:?}");
        assert!(
            error.message.contains("out of range"),
            "message for {source:?}: {}",
            error.message
        );
    }
    let source = "key: 18446744073709551616\n";
    let error = parse_error(source);
    assert_eq!(error.offset, 5);
    assert!(error.message.contains("out of range"));

    let error = parse_error("key: 1e999\n");
    assert_eq!(error.offset, 5);
    assert!(error.message.contains("out of range"));

    let (arena, root) = parse_scalar("key: 4294967296\n");
    let value = *record_field(&arena, root, "key");
    assert_eq!(arena.kind(value), NodeKind::U64);
    assert!(arena.u32(value).is_err());
    assert_eq!(arena.u64(value).unwrap(), 4_294_967_296);
    assert!(arena.i64(value).is_ok());

    let (arena, root) = parse_scalar("key: -1\n");
    let value = *record_field(&arena, root, "key");
    assert_eq!(arena.kind(value), NodeKind::I64);
    assert!(arena.u64(value).is_err());
    assert!(arena.u32(value).is_err());
    assert_eq!(arena.i64(value).unwrap(), -1);
}

#[test]
fn rejects_duplicate_record_keys_with_position() {
    for (source, offset) in [
        ("a: 1\na: 2\n", 5),
        ("'a': 1\na: 2\n", 7),
        ("a: 1\nb: 2\n\"b\": 3\n", 10),
        ("{a: 1, a: 2}\n", 7),
        ("a:\n  b: 1\n  b: 2\n", 12),
    ] {
        let error = parse_error(source);
        assert_eq!(error.offset, offset, "offset for {source:?}");
        assert!(
            error.message.contains("duplicate"),
            "message for {source:?}: {}",
            error.message
        );
    }
}

#[test]
fn reads_node_kinds_strictly_and_converts_only_exactly() {
    let source = "a: 7\nb: -3\nc: 4294967296\nd: 1.5\ne: true\nf: text\ng: ~\nh: [1]\ni: {x: 1}\n";
    let (arena, root) = parse_document(source);
    let a = *record_field(&arena, root, "a");
    let b = *record_field(&arena, root, "b");
    let c = *record_field(&arena, root, "c");
    let d = *record_field(&arena, root, "d");
    let e = *record_field(&arena, root, "e");
    let f = *record_field(&arena, root, "f");
    let g = *record_field(&arena, root, "g");
    let h = *record_field(&arena, root, "h");
    let i = *record_field(&arena, root, "i");

    assert_eq!(arena.u32(a).unwrap(), 7);
    assert_eq!(arena.u64(a).unwrap(), 7);
    assert_eq!(arena.i64(a).unwrap(), 7);
    assert_eq!(arena.i64(b).unwrap(), -3);
    assert_eq!(arena.u64(c).unwrap(), 4_294_967_296);
    assert!(arena.u32(c).is_err());
    assert_eq!(arena.f64(d).unwrap(), 1.5);
    assert!(arena.bool(e).unwrap());
    assert_eq!(arena.string(f).unwrap(), "text");
    assert_eq!(arena.kind(g), NodeKind::Null);
    assert_eq!(arena.sequence(h).unwrap().len(), 1);
    assert_eq!(arena.records(i).unwrap().len(), 1);

    for node in [a, b, c] {
        assert!(arena.string(node).is_err());
        assert!(arena.records(node).is_err());
        assert!(arena.bytes(node).is_err());
        assert!(arena.svg(node).is_err());
        assert!(arena.glb(node).is_err());
    }
    assert_eq!(arena.f64(a).unwrap(), 7.0);
    assert_eq!(arena.f64(b).unwrap(), -3.0);
    assert_eq!(arena.f64(c).unwrap(), 4_294_967_296.0);
    assert!(arena.f64(e).is_err());
    assert!(arena.f64(f).is_err());
    let error = arena.u32(c).unwrap_err();
    assert_eq!(error.node, c);
    assert!(error.message.contains("u32"));
    let error = arena.bool(a).unwrap_err();
    assert_eq!(error.node, a);
    assert!(error.message.contains("boolean"));
}

#[test]
fn parses_directly_into_arena_without_auxiliary_nodes() {
    let source = "a: [1, {b: true}]\n";
    let (arena, root) = parse_document(source);
    assert_eq!(arena.len(), 5);
    assert_eq!(arena.kind(root), NodeKind::Records);
    let a = *record_field(&arena, root, "a");
    assert_eq!(arena.kind(a), NodeKind::Seq);
    let items = arena.sequence(a).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(arena.kind(items[0]), NodeKind::U32);
    assert_eq!(arena.u32(items[0]).unwrap(), 1);
    assert_eq!(arena.kind(items[1]), NodeKind::Records);
    let b = *record_field(&arena, items[1], "b");
    assert_eq!(arena.kind(b), NodeKind::Bool);
    assert!(arena.bool(b).unwrap());
}

#[test]
fn parses_deeply_nested_block_and_flow_documents_iteratively() {
    let flow_depth = 10_000;
    let flow = format!("{}1{}", "[".repeat(flow_depth), "]".repeat(flow_depth));
    let (arena, root) = parse_document(&flow);
    let mut node = root;
    for _ in 0..flow_depth {
        assert_eq!(arena.kind(node), NodeKind::Seq);
        node = arena.sequence(node).unwrap()[0];
    }
    assert_eq!(arena.u32(node).unwrap(), 1);

    let block_depth = 1_000;
    let mut block = String::new();
    for level in 0..block_depth {
        block.push_str(&" ".repeat(level * 2));
        block.push_str("a:\n");
    }
    block.push_str(&" ".repeat(block_depth * 2));
    block.push_str("1\n");
    let (arena, root) = parse_document(&block);
    let mut node = root;
    for _ in 0..block_depth {
        assert_eq!(arena.kind(node), NodeKind::Records);
        node = *record_field(&arena, node, "a");
    }
    assert_eq!(arena.u32(node).unwrap(), 1);
}

fn text_of(arena: &NodeArena, node: NodeId) -> String {
    arena
        .string(node)
        .unwrap_or_else(|error| panic!("expected string: {error}"))
        .to_owned()
}

fn seq_items(arena: &NodeArena, node: NodeId) -> Vec<NodeId> {
    arena
        .sequence(node)
        .unwrap_or_else(|error| panic!("expected sequence: {error}"))
        .to_vec()
}

fn assert_err_contains(source: &str, needle: &str) {
    let mut arena = NodeArena::new();
    match parse(source, &mut arena) {
        Ok(root) => panic!(
            "expected an error for {source:?}, got node {:?}",
            arena.kind(root)
        ),
        Err(error) => assert!(
            error.message.contains(needle),
            "expected {needle:?} in error message {:?}",
            error.message
        ),
    }
}

#[test]
fn parses_nested_block_collections() {
    let source = r#"name: pack
items:
  - id: 1
    tags:
      - alpha
      - beta
  - id: 2
    tags: []
meta:
  enabled: true
  owner:
    name: me
"#;
    let (arena, root) = parse_document(source);
    assert_eq!(text_of(&arena, *record_field(&arena, root, "name")), "pack");
    let items = seq_items(&arena, *record_field(&arena, root, "items"));
    assert_eq!(items.len(), 2);
    let first = items[0];
    let id = *record_field(&arena, first, "id");
    assert_eq!(arena.kind(id), NodeKind::U32);
    assert_eq!(arena.u32(id).unwrap(), 1);
    let tags = seq_items(&arena, *record_field(&arena, first, "tags"));
    assert_eq!(tags.len(), 2);
    assert_eq!(text_of(&arena, tags[0]), "alpha");
    assert_eq!(text_of(&arena, tags[1]), "beta");
    let second = items[1];
    let tags2 = *record_field(&arena, second, "tags");
    assert_eq!(arena.kind(tags2), NodeKind::Seq);
    assert!(seq_items(&arena, tags2).is_empty());
    let meta = *record_field(&arena, root, "meta");
    assert!(arena.bool(*record_field(&arena, meta, "enabled")).unwrap());
    let owner = *record_field(&arena, meta, "owner");
    assert_eq!(text_of(&arena, *record_field(&arena, owner, "name")), "me");
}

#[test]
fn parses_indentless_sequence_values() {
    let (arena, root) = parse_document("key:\n- one\n- two\nother: value\n");
    let items = seq_items(&arena, *record_field(&arena, root, "key"));
    assert_eq!(items.len(), 2);
    assert_eq!(text_of(&arena, items[0]), "one");
    assert_eq!(text_of(&arena, items[1]), "two");
    assert_eq!(
        text_of(&arena, *record_field(&arena, root, "other")),
        "value"
    );
}

#[test]
fn parses_flow_collections() {
    let (arena, root) = parse_document(r#"[1, 'two', {a: true, b: [x, y]}, [], {}]"#);
    let items = seq_items(&arena, root);
    assert_eq!(items.len(), 5);
    assert_eq!(arena.kind(items[0]), NodeKind::U32);
    assert_eq!(text_of(&arena, items[1]), "two");
    let mapping = items[2];
    assert!(arena.bool(*record_field(&arena, mapping, "a")).unwrap());
    let nested = seq_items(&arena, *record_field(&arena, mapping, "b"));
    assert_eq!(nested.len(), 2);
    assert_eq!(text_of(&arena, nested[0]), "x");
    assert_eq!(text_of(&arena, nested[1]), "y");
    assert!(seq_items(&arena, items[3]).is_empty());
    assert!(arena.records(items[4]).unwrap().is_empty());

    let (arena, root) = parse_document("{\n  \"a\": 1, # comment\n  b: [2, 3],\n}\n");
    assert_eq!(arena.u32(*record_field(&arena, root, "a")).unwrap(), 1);
    let b = seq_items(&arena, *record_field(&arena, root, "b"));
    assert_eq!(arena.u32(b[0]).unwrap(), 2);
    assert_eq!(arena.u32(b[1]).unwrap(), 3);

    let (arena, root) = parse_document("[foo\n  bar, baz]\n");
    let items = seq_items(&arena, root);
    assert_eq!(items.len(), 2);
    assert_eq!(text_of(&arena, items[0]), "foo bar");
    assert_eq!(text_of(&arena, items[1]), "baz");

    let (arena, root) = parse_document("{a: , b: 2}\n");
    assert_eq!(arena.kind(*record_field(&arena, root, "a")), NodeKind::Null);
    assert_eq!(arena.u32(*record_field(&arena, root, "b")).unwrap(), 2);
}

#[test]
fn decodes_quoted_scalar_escapes() {
    let (arena, root) = parse_document(r#"'it''s'"#);
    assert_eq!(text_of(&arena, root), "it's");

    let (arena, root) = parse_document(r#""\\\"\/\0\a\b\t\n\v\f\r\e\ \N\_\L\P""#);
    let expected = "\\\"/\0\u{7}\u{8}\t\n\u{b}\u{c}\r\u{1b} \u{85}\u{a0}\u{2028}\u{2029}";
    assert_eq!(text_of(&arena, root), expected);

    let (arena, root) = parse_document(r#""\x41\u4f60\U0001F600""#);
    assert_eq!(text_of(&arena, root), "A你😀");

    let (arena, root) = parse_document("\"a\\\n  b\"");
    assert_eq!(text_of(&arena, root), "ab");
    let (arena, root) = parse_document("\"line1\n  line2\"");
    assert_eq!(text_of(&arena, root), "line1 line2");
    let (arena, root) = parse_document("'line1\n  line2'");
    assert_eq!(text_of(&arena, root), "line1 line2");
    let (arena, root) = parse_document("\"a\n\n  b\"");
    assert_eq!(text_of(&arena, root), "a\nb");
}

#[test]
fn parses_block_scalars_with_chomping() {
    let cases: &[(&str, &str)] = &[
        ("key: |\n  line1\n  line2\n", "line1\nline2\n"),
        ("key: |-\n  line1\n  line2\n", "line1\nline2"),
        ("key: |+\n  line1\n  line2\n\n\n", "line1\nline2\n\n\n"),
        ("key: |\n  a\n\n  b\n", "a\n\nb\n"),
        ("key: |2\n    text\n", "  text\n"),
        ("|\n foo\n", "foo\n"),
        ("--- |1\n foo\n", "foo\n"),
        ("|2\n  foo\n", "foo\n"),
        ("key: >\n  foo\n  bar\n\n  baz\n", "foo bar\nbaz\n"),
        ("key: >-\n  foo\n  bar\n", "foo bar"),
        (
            "key: >\n  foo\n    indented\n  bar\n",
            "foo\n  indented\nbar\n",
        ),
        ("key: >+\n  foo\n\n", "foo\n\n"),
        ("key: |+\n  foo", "foo"),
    ];
    for &(source, expected) in cases {
        let (arena, root) = parse_document(source);
        let value = if source.starts_with("key:") {
            *record_field(&arena, root, "key")
        } else {
            root
        };
        assert_eq!(text_of(&arena, value), expected, "source {source:?}");
    }
    assert_err_contains("key: |x\n", "block scalar");
}

#[test]
fn handles_comments_and_hash_characters() {
    let source = r#"# header comment
key: value # trailing comment
list:
  - one # item comment
  # comment between items
  - two
hashed: a#b
flow: [a, b # flow comment
]
"#;
    let (arena, root) = parse_document(source);
    assert_eq!(text_of(&arena, *record_field(&arena, root, "key")), "value");
    let list = seq_items(&arena, *record_field(&arena, root, "list"));
    assert_eq!(list.len(), 2);
    assert_eq!(text_of(&arena, list[0]), "one");
    assert_eq!(text_of(&arena, list[1]), "two");
    assert_eq!(
        text_of(&arena, *record_field(&arena, root, "hashed")),
        "a#b"
    );
    let flow = seq_items(&arena, *record_field(&arena, root, "flow"));
    assert_eq!(flow.len(), 2);
    assert_eq!(text_of(&arena, flow[0]), "a");
    assert_eq!(text_of(&arena, flow[1]), "b");
}

#[test]
fn rejects_anchors_aliases_tags_directives_and_merge_keys() {
    assert_err_contains("a: &anchor 1\n", "anchor");
    assert_err_contains("a: *alias\n", "alias");
    assert_err_contains("a: !tag value\n", "tag");
    assert_err_contains("a: !!str value\n", "tag");
    assert_err_contains("&root a: 1\n", "anchor");
    assert_err_contains("- *a\n", "alias");
    assert_err_contains("[&a 1]\n", "anchor");
    assert_err_contains("{a: !t 1}\n", "tag");
    assert_err_contains("<<: 1\n", "merge");
    assert_err_contains("{<<: 1}\n", "merge");
    let (arena, root) = parse_document("\"<<\": 1\n");
    assert_eq!(arena.u32(*record_field(&arena, root, "<<")).unwrap(), 1);

    assert_err_contains("%YAML 1.2\n---\na: b\n", "directive");
    assert_err_contains("%TAG !e! tag:example.com,2000:\n---\na: b\n", "directive");

    let (arena, root) = parse_document("a: x&y\nb: p*q\nc: m!n\n");
    assert_eq!(text_of(&arena, *record_field(&arena, root, "a")), "x&y");
    assert_eq!(text_of(&arena, *record_field(&arena, root, "b")), "p*q");
    assert_eq!(text_of(&arena, *record_field(&arena, root, "c")), "m!n");
}

#[test]
fn rejects_multiple_documents_and_trailing_content() {
    assert_err_contains("a: 1\n---\nb: 2\n", "multiple");
    assert_err_contains("---\na: 1\n---\nb: 2\n", "multiple");
    assert_err_contains("--- a\n--- b\n", "multiple");
    assert_err_contains("a: 1\n...\nb: 2\n", "unexpected");
    assert_err_contains("a: 1\nb: 2\n---\n", "multiple");
    assert_err_contains("[a] junk\n", "unexpected");
    assert!(parse_document("a: 1\n...\n").0.len() > 0);
    assert!(parse_document("---\na: 1\n...\n").0.len() > 0);
}

#[test]
fn parses_root_scalars_sequences_and_empty_documents() {
    let (arena, root) = parse_document("hello");
    assert_eq!(text_of(&arena, root), "hello");
    assert_eq!(arena.kind(root), NodeKind::Str);
    assert_eq!(
        arena.span(root),
        SourceSpan {
            start: 0,
            length: 5
        }
    );

    let (arena, root) = parse_document("hello\nworld\n");
    assert_eq!(text_of(&arena, root), "hello world");

    let (arena, root) = parse_document("- one\n- two\n");
    let items = seq_items(&arena, root);
    assert_eq!(items.len(), 2);
    assert_eq!(text_of(&arena, items[0]), "one");
    assert_eq!(text_of(&arena, items[1]), "two");
    assert_eq!(arena.span(root).start, 0);

    let (arena, root) = parse_document("---\n- a\n...\n");
    assert_eq!(seq_items(&arena, root).len(), 1);
    assert_eq!(text_of(&arena, seq_items(&arena, root)[0]), "a");

    for source in ["", "# only a comment\n", "   \n\n"] {
        let (arena, root) = parse_document(source);
        assert_eq!(arena.kind(root), NodeKind::Null);
        assert_eq!(arena.kind(root), NodeKind::Null);
    }
    let (arena, root) = parse_document("---\n");
    assert_eq!(arena.kind(root), NodeKind::Null);
}

#[test]
fn records_node_spans() {
    let (arena, root) = parse_document("key: value\n");
    let value = *record_field(&arena, root, "key");
    assert_eq!(
        arena.span(value),
        SourceSpan {
            start: 5,
            length: 5
        }
    );
    assert_eq!(
        arena.span(root),
        SourceSpan {
            start: 0,
            length: 10
        }
    );

    let (arena, root) = parse_document("'key': \"a b\"\n");
    let value = *record_field(&arena, root, "key");
    assert_eq!(
        arena.span(value),
        SourceSpan {
            start: 7,
            length: 5
        }
    );

    let (arena, root) = parse_document("- a\n- b\n");
    let items = seq_items(&arena, root);
    assert_eq!(
        arena.span(items[0]),
        SourceSpan {
            start: 2,
            length: 1
        }
    );
    assert_eq!(
        arena.span(items[1]),
        SourceSpan {
            start: 6,
            length: 1
        }
    );
    assert_eq!(
        arena.span(root),
        SourceSpan {
            start: 0,
            length: 7
        }
    );
}

#[test]
fn rejects_malformed_indentation_and_flow() {
    assert_err_contains("a:\n  b: 1\n c: 2\n", "indentation");
    assert_err_contains("a: 1\n  b: 2\n", "mapping values");
    assert_err_contains("a:\n  b: 1\n   c: 2\n", "mapping values");
    assert_err_contains("a: b: c\n", "mapping values");
    assert_err_contains("a: 1\nb\n", "expected ':'");
    assert_err_contains("[1, 2\n", "unterminated");
    assert_err_contains("{a: 1\n", "unterminated");
    assert_err_contains("[1,,2]\n", "unexpected");
    assert_err_contains("{a 1}\n", "expected ':'");
    assert_err_contains("\"unterminated\n", "unterminated");
    assert_err_contains("'unterminated\n", "unterminated");
    assert_err_contains("a: \"bad\\q\"\n", "escape");
    assert_err_contains("key: |\n  x\n y\n", "indentation");
    assert_err_contains("[a]: b\n", "mapping keys must be scalars");
}

fn load_u8(source: &str) -> Result<u8, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.u8(root)
}
fn load_u16(source: &str) -> Result<u16, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.u16(root)
}
fn load_u32(source: &str) -> Result<u32, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.u32(root)
}
fn load_u64(source: &str) -> Result<u64, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.u64(root)
}
fn load_i8(source: &str) -> Result<i8, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.i8(root)
}
fn load_i32(source: &str) -> Result<i32, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.i32(root)
}
fn load_i64(source: &str) -> Result<i64, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.i64(root)
}
fn load_f32(source: &str) -> Result<f32, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.f32(root)
}
fn load_f64(source: &str) -> Result<f64, ccineud_resources::node::NodeError> {
    let (arena, root) = parse_document(source);
    arena.f64(root)
}

#[test]
fn integer_and_float_conversions_are_exact_and_checked() {
    assert_eq!(load_u8("255\n").expect("u8 max"), 255);
    assert!(load_u8("256\n").is_err());
    assert!(load_u8("-1\n").is_err());
    assert_eq!(load_u16("257\n").expect("widening u16"), 257);
    assert!(load_u8("257\n").is_err());
    assert_eq!(load_i32("-32768\n").expect("signed"), -32768);
    assert_eq!(load_i8("-128\n").expect("i8 min"), -128);
    assert!(load_i8("128\n").is_err());
    assert!(load_u16("-1\n").is_err());
    assert!(load_i64("18446744073709551615\n").is_err());
    assert_eq!(
        load_u64("18446744073709551615\n").expect("u64 max"),
        u64::MAX
    );
    assert!(parse_error("18446744073709551616\n")
        .message
        .contains("out of range"));
    assert_eq!(
        load_i64("-9223372036854775808\n").expect("i64 min"),
        i64::MIN
    );
    assert!(load_i64("9223372036854775808\n").is_err());
    assert_eq!(load_u32("2.0\n").expect("integral float"), 2);
    assert_eq!(load_i8("-1.0\n").expect("negative integral float"), -1);
    assert!(load_u8("2.5\n").is_err());
    assert!(load_u8("256.0\n").is_err());
    assert!(load_u8("-1.0\n").is_err());

    assert_eq!(load_f64("1\n").expect("int to f64"), 1.0);
    assert_eq!(load_f32("1\n").expect("int to f32"), 1.0);
    assert_eq!(load_f32("16777216\n").expect("2^24 to f32"), 16777216.0);
    assert!(load_f32("16777217\n").is_err());
    assert_eq!(load_f64("16777217\n").expect("2^24+1 to f64"), 16777217.0);
    assert_eq!(
        load_f64("9007199254740992\n").expect("2^53 to f64"),
        9007199254740992.0
    );
    assert!(load_f64("9007199254740993\n").is_err());
    assert_eq!(load_f32("1.5\n").expect("exact f32"), 1.5);
    assert!(load_f32("0.1\n").is_err());
    assert!(load_f32("1e300\n").is_err());
    assert_eq!(
        load_f64("-0.0\n").expect("negative zero").to_bits(),
        (-0.0f64).to_bits()
    );
    assert!(load_f64(".inf\n").expect("infinity").is_infinite());
    assert!(load_f64(".nan\n").expect("nan").is_nan());

    assert!(load_u32("\"1\"\n").is_err());
    assert!(load_u32("true\n").is_err());
    assert!(load_u32("null\n").is_err());
    assert!(load_f64("\"1\"\n").is_err());
    assert!(load_f64("false\n").is_err());
    assert!(load_f32(".nan\n").expect("nan narrows").is_nan());
    assert!(load_f32(".inf\n").expect("inf narrows").is_infinite());
    assert_eq!(load_i32("2147483647\n").expect("i32 max"), i32::MAX);
    assert!(load_i32("2147483648\n").is_err());
    assert!(load_i32("-2147483649\n").is_err());
}

#[test]
fn records_flow_and_null_node_spans() {
    let source = "[a, b]\n";
    let (arena, root) = parse_document(source);
    assert_eq!(
        arena.span(root),
        SourceSpan {
            start: 0,
            length: 6
        }
    );
    let items = seq_items(&arena, root);
    assert_eq!(
        arena.span(items[0]),
        SourceSpan {
            start: 1,
            length: 1
        }
    );
    assert_eq!(
        arena.span(items[1]),
        SourceSpan {
            start: 4,
            length: 1
        }
    );

    let (arena, root) = parse_document("{a: [1, 2]}\n");
    assert_eq!(
        arena.span(root),
        SourceSpan {
            start: 0,
            length: 11
        }
    );
    let seq = *record_field(&arena, root, "a");
    assert_eq!(
        arena.span(seq),
        SourceSpan {
            start: 4,
            length: 6
        }
    );

    let (arena, root) = parse_document("a:\n");
    let value = *record_field(&arena, root, "a");
    assert_eq!(arena.kind(value), NodeKind::Null);
    assert_eq!(
        arena.span(value),
        SourceSpan {
            start: 2,
            length: 0
        }
    );
    assert_eq!(
        arena.span(root),
        SourceSpan {
            start: 0,
            length: 2
        }
    );
}

#[test]
fn appends_nodes_to_an_existing_arena() {
    let mut arena = NodeArena::new();
    let first = parse("1", &mut arena).expect("first document");
    let second = parse("two", &mut arena).expect("second document");
    assert_eq!(arena.len(), 2);
    assert_ne!(first, second);
    assert_eq!(arena.u32(first).unwrap(), 1);
    assert_eq!(arena.string(second).unwrap(), "two");
}
