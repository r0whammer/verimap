//! Check the decimal wire format independently of the protocol parser.
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use verimap_protocol::U64String;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn canonical_revision_round_trip(n in any::<u64>()) {
        let expected = format!(r#""{n}""#);
        let encoded = serde_json::to_string(&U64String(n)).unwrap();
        prop_assert_eq!(&encoded, &expected);
        let decoded: U64String = serde_json::from_str(&expected).unwrap();
        prop_assert_eq!(decoded.0, n);
        for invalid in [n.to_string(), format!(r#""0{n}""#), format!(r#""+{n}""#)] {
            prop_assert!(serde_json::from_str::<U64String>(&invalid).is_err());
        }
    }
}
