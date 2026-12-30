//! `@components` is refused: the engine changes components only after a reinforcer.
#![cfg(feature = "dsl")]

use contingency::dsl::{from_dsl_str, spec_from_dsl_str, BridgeError};

#[test]
fn components_are_refused() {
    for text in [
        "Mult(FR 2, FR 3) @components(duration=60-s)",
        "Chain(FR 1, Mult(FR 2, FR 3) @components(duration=60-s))",
        "@components(order=\"random\")\n\nMix(FR 2, FR 3)",
    ] {
        let error = spec_from_dsl_str(text).expect_err(text);
        assert!(
            matches!(error, BridgeError::Unrepresentable(_)),
            "{text}: {error}"
        );
        assert!(from_dsl_str(text).is_err(), "{text}");
    }
    assert!(from_dsl_str("Mult(FR 2, FR 3)").is_ok());
}
