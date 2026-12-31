//! The messages of `docs/*/apparatus-wire.md` against `hw::wire`. The
//! examples are read from the documents, so an example that the types
//! cannot read, or that they write differently, fails here.

use contingency::hw::wire::{ApparatusMessage, HostMessage};
use serde_json::Value;

const EN: &str = include_str!("../docs/en/apparatus-wire.md");
const JA: &str = include_str!("../docs/ja/apparatus-wire.md");

/// The lines of each `jsonl` block, in the order of the document.
fn examples(doc: &str) -> Vec<Vec<&str>> {
    doc.split("```jsonl\n")
        .skip(1)
        .map(|rest| rest.split("```").next().unwrap().lines().collect())
        .collect()
}

fn type_of(line: &str) -> String {
    let value: Value = serde_json::from_str(line).unwrap();
    value["type"].as_str().unwrap().to_string()
}

fn assert_covers(lines: &[&str], types: &[&str]) {
    for ty in types {
        assert!(
            lines.iter().any(|l| type_of(l) == *ty),
            "no example of {ty}"
        );
    }
}

#[test]
fn every_example_survives_a_round_trip() {
    let blocks = examples(EN);
    assert_eq!(blocks.len(), 2, "one block per direction");
    assert_covers(&blocks[0], HostMessage::TYPES);
    assert_covers(&blocks[1], ApparatusMessage::TYPES);
    for line in &blocks[0] {
        let msg = HostMessage::parse(line).unwrap().expect(line);
        assert_eq!(msg.to_line(), format!("{line}\n"));
    }
    for line in &blocks[1] {
        let msg = ApparatusMessage::parse(line).unwrap().expect(line);
        assert_eq!(msg.to_line(), format!("{line}\n"));
    }
}

#[test]
fn both_documents_have_the_same_examples() {
    assert_eq!(examples(EN), examples(JA));
}

#[test]
fn unknown_keys_and_types_are_ignored() {
    let line = r#"{"type":"response","time":1,"operandum":"left","seq":7}"#;
    assert_eq!(
        ApparatusMessage::parse(line).unwrap(),
        Some(ApparatusMessage::Response {
            time: 1.0,
            operandum: "left".into()
        })
    );
    assert_eq!(
        HostMessage::parse(r#"{"type":"stop","why":"x"}"#).unwrap(),
        Some(HostMessage::Stop)
    );
    assert_eq!(HostMessage::parse(r#"{"type":"later"}"#).unwrap(), None);
    // A message of the other direction is an unknown type too.
    assert_eq!(HostMessage::parse(line).unwrap(), None);
    assert_eq!(HostMessage::parse("  \r\n").unwrap(), None);
}

#[test]
fn a_line_that_cannot_be_read_is_an_error() {
    for line in [
        "not json",
        "[1]",
        r#"{"cmd":"start"}"#,
        r#"{"type":3}"#,
        r#"{"type":"reinforcer","time":1.0}"#,
        r#"{"type":"reinforcer","time":"1","channel":"food"}"#,
        r#"{"type":"reinforcer","time":1.0,"channel":"food","duration":-1.0}"#,
        r#"{"type":"stimulus","time":1.0,"stimulus":"light"}"#,
    ] {
        assert!(HostMessage::parse(line).is_err(), "{line}");
    }
}
