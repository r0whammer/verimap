use super::*;
use proptest::prelude::*;
use serde_json::json;

const SOURCE: &str = "0123456789abcdef0123456789ABCDEF";

fn hello() -> Value {
    json!({"v":1,"kind":"hello","source":SOURCE,"clock":"phone-perf",
           "wall_unix_ms":"1765800000000","t_us":"1000","ua":"Mozilla/5.0 (Linux; Android 16; Pixel 7)"})
}

fn gps() -> Value {
    json!({"v":1,"kind":"gps","seq":"0","t_us":"2000","fix_unix_ms":"1765800000001",
           "lat_deg":-33.86,"lon_deg":151.2,"alt_ellipsoid_m":40.5,"h_acc_m":4.5,
           "v_acc_m":3.0,"heading_deg":null,"speed_mps":0.4})
}

fn orientation() -> Value {
    json!({"v":1,"kind":"orientation","seq":"1","t_us":"3000","absolute":true,
           "quat_xyzw":[0.0,0.0,0.0,1.0004]})
}

fn motion() -> Value {
    json!({"v":1,"kind":"motion","seq":"2","t_us":"4000","accel_mps2":[0.1,-0.2,0.05],
           "accel_incl_gravity_mps2":[0.1,9.6,0.3],"gyro_rps":null,"interval_ms":16.7})
}

fn with(mut base: Value, field: &str, value: Value) -> String {
    base[field] = value;
    base.to_string()
}

fn parse(v: &Value) -> Result<LiveMessage, LiveParseError> {
    parse_live_message(&v.to_string())
}

#[test]
fn accepts_each_kind_and_normalizes() {
    let LiveMessage::Hello(h) = parse(&hello()).unwrap() else {
        panic!("hello");
    };
    assert_eq!(h.source, SOURCE.to_ascii_lowercase());
    assert_eq!((h.wall_unix_ms, h.t_us), (1_765_800_000_000, 1000));
    let LiveMessage::Sample { seq, t_us, sample } = parse(&gps()).unwrap() else {
        panic!("gps");
    };
    assert_eq!((seq, t_us, sample.kind()), (0, 2000, "gps"));
    let LiveSample::Gps(g) = sample else {
        panic!("gps sample")
    };
    assert_eq!(g.alt_ellipsoid_m, Some(40.5));
    assert_eq!(g.heading_deg, None);
    let LiveMessage::Sample { sample, .. } = parse(&orientation()).unwrap() else {
        panic!("orientation");
    };
    assert_eq!(sample.kind(), "orientation");
    let LiveSample::Orientation(o) = sample else {
        panic!("orientation sample")
    };
    // Within tolerance, divided by its norm.
    assert_eq!(o.quat_xyzw, [0.0, 0.0, 0.0, 1.0]);
    let LiveMessage::Sample { sample, .. } = parse(&motion()).unwrap() else {
        panic!("motion");
    };
    assert_eq!(sample.kind(), "motion");
    // Nullable fields may also be omitted.
    let mut sparse = gps();
    let map = sparse.as_object_mut().unwrap();
    for key in ["alt_ellipsoid_m", "v_acc_m", "heading_deg", "speed_mps"] {
        map.remove(key);
    }
    assert!(parse(&sparse).is_ok());
}

#[test]
fn size_version_and_kind_are_checked_in_order() {
    let mut big = hello();
    big["ua"] = json!("a".repeat(LIVE_MAX_MESSAGE_BYTES));
    // Oversized wins over every other problem.
    assert_eq!(parse(&big), Err(LiveParseError::TooLarge));
    let exact = format!("{:width$}", "", width = LIVE_MAX_MESSAGE_BYTES);
    assert_eq!(parse_live_message(&exact), Err(LiveParseError::Malformed));
    assert_eq!(
        parse_live_message(&with(gps(), "v", json!(2))),
        Err(LiveParseError::UnsupportedVersion)
    );
    // An unsupported version is reported before an unknown kind.
    let mut both = gps();
    both["v"] = json!(0);
    both["kind"] = json!("lidar");
    assert_eq!(parse(&both), Err(LiveParseError::UnsupportedVersion));
    assert_eq!(
        parse_live_message(&with(gps(), "kind", json!("lidar"))),
        Err(LiveParseError::UnknownKind)
    );
    for bad in [
        "",
        "[]",
        "{",
        "null",
        r#"{"kind":"gps"}"#,
        r#"{"v":"1","kind":"gps"}"#,
        r#"{"v":1.5,"kind":"gps"}"#,
        r#"{"v":-1,"kind":"gps"}"#,
        r#"{"v":1}"#,
        r#"{"v":1,"kind":7}"#,
    ] {
        assert_eq!(
            parse_live_message(bad),
            Err(LiveParseError::Malformed),
            "{bad}"
        );
    }
    // Unknown fields, missing fields, wrong types.
    assert_eq!(
        parse_live_message(&with(gps(), "extra", json!(1))),
        Err(LiveParseError::Malformed)
    );
    let mut missing = gps();
    missing.as_object_mut().unwrap().remove("h_acc_m");
    assert_eq!(parse(&missing), Err(LiveParseError::Malformed));
    assert_eq!(
        parse_live_message(&with(gps(), "seq", json!(5))),
        Err(LiveParseError::Malformed)
    );
    assert_eq!(
        parse_live_message(&with(orientation(), "quat_xyzw", json!([0, 0, 1]))),
        Err(LiveParseError::Malformed)
    );
}

#[test]
fn non_finite_numbers_cannot_be_smuggled_in() {
    // JSON has no NaN/Infinity tokens, and an out-of-range literal is not a
    // finite f64: both are malformed.
    for text in [
        gps().to_string().replace("4.5", "NaN"),
        gps().to_string().replace("4.5", "Infinity"),
        gps().to_string().replace("4.5", "1e999"),
        gps().to_string().replace("-33.86", "-1e400"),
    ] {
        assert_eq!(
            parse_live_message(&text),
            Err(LiveParseError::Malformed),
            "{text}"
        );
    }
    // The finite checks themselves, for validated values.
    assert_eq!(
        finite("x", f64::NAN),
        Err(LiveParseError::NonFinite { field: "x" })
    );
    assert_eq!(
        bounded_vector("gyro_rps", [0.0, f64::INFINITY, 0.0], 1.0),
        Err(LiveParseError::NonFinite { field: "gyro_rps" })
    );
    assert_eq!(
        unit_quaternion([f64::NAN, 0.0, 0.0, 1.0]),
        Err(LiveParseError::NonFinite { field: "quat_xyzw" })
    );
    assert_eq!(
        within("lat_deg", f64::NEG_INFINITY, -90.0, 90.0),
        Err(LiveParseError::NonFinite { field: "lat_deg" })
    );
    assert_eq!(
        accuracy("h_acc_m", f64::INFINITY),
        Err(LiveParseError::NonFinite { field: "h_acc_m" })
    );
}

#[test]
fn decimal_strings_distinguish_malformed_from_overflow() {
    assert_eq!(u64_field("seq", "18446744073709551615"), Ok(u64::MAX));
    for bad in ["", "01", "-1", "+1", " 1", "1.0", "1e3", "0x10", "١"] {
        assert_eq!(
            u64_field("seq", bad),
            Err(LiveParseError::InvalidU64 { field: "seq" }),
            "{bad:?}"
        );
    }
    for big in ["18446744073709551616", "99999999999999999999999"] {
        assert_eq!(
            u64_field("t_us", big),
            Err(LiveParseError::U64Overflow { field: "t_us" })
        );
    }
    assert_eq!(
        parse_live_message(&with(gps(), "t_us", json!("18446744073709551616"))),
        Err(LiveParseError::U64Overflow { field: "t_us" })
    );
    assert_eq!(
        parse_live_message(&with(hello(), "wall_unix_ms", json!("007"))),
        Err(LiveParseError::InvalidU64 {
            field: "wall_unix_ms"
        })
    );
    assert_eq!(
        parse_live_message(&with(motion(), "seq", json!("1.5"))),
        Err(LiveParseError::InvalidU64 { field: "seq" })
    );
    assert_eq!(
        parse_live_message(&with(gps(), "fix_unix_ms", json!(""))),
        Err(LiveParseError::InvalidU64 {
            field: "fix_unix_ms"
        })
    );
    assert_eq!(
        parse_live_message(&with(orientation(), "t_us", json!("x"))),
        Err(LiveParseError::InvalidU64 { field: "t_us" })
    );
}

#[test]
fn ranges_are_closed_where_documented() {
    let out = |field| Err(LiveParseError::OutOfRange { field });
    let gps_case = |field: &str, value: Value| parse_live_message(&with(gps(), field, value));
    assert!(gps_case("lat_deg", json!(90.0)).is_ok());
    assert!(gps_case("lat_deg", json!(-90.0)).is_ok());
    assert_eq!(gps_case("lat_deg", json!(90.000_001)), out("lat_deg"));
    assert!(gps_case("lon_deg", json!(-180.0)).is_ok());
    assert_eq!(gps_case("lon_deg", json!(180.5)), out("lon_deg"));
    assert_eq!(gps_case("h_acc_m", json!(0.0)), out("h_acc_m"));
    assert_eq!(gps_case("h_acc_m", json!(-1.0)), out("h_acc_m"));
    assert!(gps_case("h_acc_m", json!(MAX_ACCURACY_M)).is_ok());
    assert_eq!(
        gps_case("h_acc_m", json!(MAX_ACCURACY_M + 1.0)),
        out("h_acc_m")
    );
    assert_eq!(gps_case("v_acc_m", json!(0.0)), out("v_acc_m"));
    assert_eq!(
        gps_case("alt_ellipsoid_m", json!(-12_000.1)),
        out("alt_ellipsoid_m")
    );
    assert!(gps_case("heading_deg", json!(0.0)).is_ok());
    assert_eq!(gps_case("heading_deg", json!(360.0)), out("heading_deg"));
    assert_eq!(gps_case("heading_deg", json!(-0.1)), out("heading_deg"));
    assert_eq!(gps_case("speed_mps", json!(-0.1)), out("speed_mps"));
    assert_eq!(gps_case("speed_mps", json!(501.0)), out("speed_mps"));
    let motion_case = |field: &str, value: Value| parse_live_message(&with(motion(), field, value));
    assert_eq!(motion_case("interval_ms", json!(0.0)), out("interval_ms"));
    assert!(motion_case("interval_ms", json!(1000.0)).is_ok());
    assert_eq!(
        motion_case("interval_ms", json!(1000.1)),
        out("interval_ms")
    );
    assert_eq!(
        motion_case("accel_mps2", json!([150.0, 150.0, 0.0])),
        out("accel_mps2")
    );
    assert_eq!(
        motion_case("accel_incl_gravity_mps2", json!([0.0, 0.0, -201.0])),
        out("accel_incl_gravity_mps2")
    );
    assert_eq!(
        motion_case("gyro_rps", json!([0.0, 51.0, 0.0])),
        out("gyro_rps")
    );
    assert!(motion_case("gyro_rps", json!([0.0, 49.9, 0.0])).is_ok());
}

#[test]
fn quaternion_tolerance_and_text_rules() {
    let quat = |q: Value| parse_live_message(&with(orientation(), "quat_xyzw", q));
    assert!(quat(json!([0.0, 0.0, 0.0, 1.0 + QUAT_NORM_TOLERANCE * 0.9])).is_ok());
    assert!(quat(json!([0.0, 0.0, 0.0, -(1.0 - QUAT_NORM_TOLERANCE * 0.9)])).is_ok());
    for bad in [
        json!([0.0, 0.0, 0.0, 1.0 + QUAT_NORM_TOLERANCE * 1.1]),
        json!([0.0, 0.0, 0.0, 0.0]),
        json!([1.0, 1.0, 0.0, 0.0]),
    ] {
        assert_eq!(quat(bad), Err(LiveParseError::RotationNotUnit));
    }
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let LiveMessage::Sample {
        sample: LiveSample::Orientation(o),
        ..
    } = quat(json!([h * 1.0005, 0.0, 0.0, h * 1.0005])).unwrap()
    else {
        panic!("orientation");
    };
    let [x, y, z, w] = o.quat_xyzw;
    assert!(((x * x + y * y + z * z + w * w).sqrt() - 1.0).abs() < 1e-12);

    let text = |field: &str, value: Value| parse_live_message(&with(hello(), field, value));
    let invalid = |field| Err(LiveParseError::InvalidText { field });
    assert_eq!(text("source", json!("abc")), invalid("source"));
    assert_eq!(
        text("source", json!(format!("{}g", &SOURCE[1..]))),
        invalid("source")
    );
    assert_eq!(
        text("source", json!(format!("{SOURCE}0"))),
        invalid("source")
    );
    assert_eq!(text("ua", json!("tab\there")), invalid("ua"));
    assert!(text("ua", json!("é".repeat(UA_MAX_CHARS))).is_ok());
    assert_eq!(
        text("ua", json!("a".repeat(UA_MAX_CHARS + 1))),
        invalid("ua")
    );
    assert_eq!(
        text("clock", json!("wall")),
        Err(LiveParseError::UnsupportedClock)
    );
}

#[test]
fn errors_name_their_code_and_field() {
    let all = [
        LiveParseError::TooLarge,
        LiveParseError::Malformed,
        LiveParseError::UnsupportedVersion,
        LiveParseError::UnknownKind,
        LiveParseError::InvalidU64 { field: "seq" },
        LiveParseError::U64Overflow { field: "seq" },
        LiveParseError::NonFinite { field: "lat_deg" },
        LiveParseError::OutOfRange { field: "lat_deg" },
        LiveParseError::InvalidText { field: "ua" },
        LiveParseError::UnsupportedClock,
        LiveParseError::RotationNotUnit,
    ];
    for e in all {
        let wire = serde_json::to_value(e.code()).unwrap();
        assert_eq!(wire, json!(e.code().as_str()));
        assert!(e.to_string().starts_with(e.code().as_str()));
        if let Some(field) = e.field() {
            assert!(e.to_string().ends_with(field));
        }
    }
    for code in [
        LiveRejectCode::NoHello,
        LiveRejectCode::HelloConflict,
        LiveRejectCode::ConflictingDuplicate,
        LiveRejectCode::OutsideWindow,
        LiveRejectCode::BeforeHello,
        LiveRejectCode::PoseRejected,
        LiveRejectCode::JournalFull,
        LiveRejectCode::SceneRefused,
    ] {
        assert_eq!(serde_json::to_value(code).unwrap(), json!(code.as_str()));
    }
}

#[test]
fn schema_documents_both_directions() {
    let schema = serde_json::to_value(schemars::schema_for!(LiveSensorsSchema)).unwrap();
    let text = schema.to_string();
    for needle in ["phone-perf", "quat_xyzw", "pose_rejected", "pose_rejects"] {
        assert!(text.contains(needle), "{needle}");
    }
}

proptest! {
    #[test]
    fn arbitrary_text_never_panics(text in ".{0,300}") {
        let _ = parse_live_message(&text);
    }

    #[test]
    fn decimal_round_trip(v in any::<u64>()) {
        prop_assert_eq!(u64_field("seq", &v.to_string()), Ok(v));
        let overflowed = format!("{v}0");
        if v > u64::MAX / 10 {
            prop_assert_eq!(
                u64_field("seq", &overflowed),
                Err(LiveParseError::U64Overflow { field: "seq" })
            );
        }
    }

    #[test]
    fn accepted_quaternions_are_unit(
        q in prop::array::uniform4(-1.0f64..1.0),
        scale in 0.0f64..2.0,
    ) {
        let [x, y, z, w] = q;
        let n = (x * x + y * y + z * z + w * w).sqrt();
        prop_assume!(n > 1e-3);
        let scaled = q.map(|c| c / n * scale);
        match unit_quaternion(scaled) {
            Ok(u) => {
                prop_assert!((scale - 1.0).abs() <= QUAT_NORM_TOLERANCE + 1e-12);
                let [a, b, c, d] = u;
                prop_assert!(((a * a + b * b + c * c + d * d).sqrt() - 1.0).abs() < 1e-12);
            }
            Err(e) => {
                prop_assert_eq!(e, LiveParseError::RotationNotUnit);
                prop_assert!((scale - 1.0).abs() >= QUAT_NORM_TOLERANCE - 1e-12);
            }
        }
    }

    #[test]
    fn latitude_outside_range_is_refused(lat in prop_oneof![-1e6f64..-90.000_001, 90.000_001f64..1e6]) {
        prop_assert_eq!(
            parse_live_message(&with(gps(), "lat_deg", json!(lat))),
            Err(LiveParseError::OutOfRange { field: "lat_deg" })
        );
    }

    #[test]
    fn valid_fixes_round_trip(
        lat in -90.0f64..=90.0,
        lon in -180.0f64..=180.0,
        acc in 0.001f64..=MAX_ACCURACY_M,
        seq in any::<u64>(),
    ) {
        let mut v = gps();
        v["lat_deg"] = json!(lat);
        v["lon_deg"] = json!(lon);
        v["h_acc_m"] = json!(acc);
        v["seq"] = json!(seq.to_string());
        let LiveMessage::Sample { seq: got, sample: LiveSample::Gps(g), .. } = parse(&v).unwrap() else {
            panic!("gps");
        };
        prop_assert_eq!(got, seq);
        // serde_json's default float parser may differ from the shortest
        // round-trip text by one unit in the last place.
        for (got, want) in [(g.lat_deg, lat), (g.lon_deg, lon), (g.h_acc_m, acc)] {
            prop_assert!((got - want).abs() <= want.abs() * 1e-15, "{got} vs {want}");
        }
    }
}

#[test]
fn screen_angles_are_the_four_quadrants() {
    for angle in [0u16, 90, 180, 270] {
        let text =
            json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":angle}).to_string();
        let LiveMessage::Sample { seq, t_us, sample } = parse_live_message(&text).unwrap() else {
            panic!("screen");
        };
        assert_eq!((seq, t_us), (4, 9));
        assert_eq!(
            sample,
            LiveSample::Screen(ScreenSample { angle_deg: angle })
        );
        assert_eq!(sample.kind(), "screen");
    }
    for bad in [json!(45), json!(360), json!(-90)] {
        let text = json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":bad}).to_string();
        let err = parse_live_message(&text).unwrap_err();
        assert!(
            matches!(
                err,
                LiveParseError::OutOfRange { field: "angle_deg" } | LiveParseError::Malformed
            ),
            "{bad}: {err:?}"
        );
    }
    let fractional =
        json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":90.5}).to_string();
    assert_eq!(
        parse_live_message(&fractional),
        Err(LiveParseError::Malformed)
    );
    let extra =
        json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":0,"type":"x"}).to_string();
    assert_eq!(parse_live_message(&extra), Err(LiveParseError::Malformed));
}
