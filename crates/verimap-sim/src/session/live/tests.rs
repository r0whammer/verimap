use super::*;
use proptest::prelude::*;
use serde_json::{Value, json};

const SOURCE: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
const T0: u64 = 5_000_000;

fn hello() -> String {
    json!({"v":1,"kind":"hello","source":SOURCE,"clock":"phone-perf",
           "wall_unix_ms":"1765800000000","t_us":T0.to_string(),"ua":"test"})
    .to_string()
}

fn gps(seq: u64, t_us: u64, lat: f64, lon: f64, alt: Option<f64>, h_acc: f64) -> String {
    json!({"v":1,"kind":"gps","seq":seq.to_string(),"t_us":t_us.to_string(),
           "fix_unix_ms":"1765800000500","lat_deg":lat,"lon_deg":lon,
           "alt_ellipsoid_m":alt,"h_acc_m":h_acc,"v_acc_m":3.92,
           "heading_deg":null,"speed_mps":null})
    .to_string()
}

fn site_fix(seq: u64, t_us: u64) -> String {
    gps(seq, t_us, 38.75, -98.35, Some(0.0), 4.0)
}

fn orientation(seq: u64, t_us: u64, absolute: bool, q: [f64; 4]) -> String {
    json!({"v":1,"kind":"orientation","seq":seq.to_string(),"t_us":t_us.to_string(),
           "absolute":absolute,"quat_xyzw":q})
    .to_string()
}

fn motion(seq: u64, t_us: u64) -> String {
    json!({"v":1,"kind":"motion","seq":seq.to_string(),"t_us":t_us.to_string(),
           "accel_mps2":[0.0,0.1,0.0],"accel_incl_gravity_mps2":[0.0,9.8,0.0],
           "gyro_rps":[0.01,0.0,0.0],"interval_ms":16.0})
    .to_string()
}

fn batch(session: &mut LiveSession, messages: &[String]) -> LiveBatchDto {
    match session.push_batch(messages) {
        LiveIngestEventDto::Batch(b) => *b,
        other => panic!("{other:?}"),
    }
}

fn first_fix() -> LiveSession {
    LiveSession::new(AnchorPolicy::default()).unwrap()
}

fn codes(b: &LiveBatchDto) -> Vec<(u32, &'static str)> {
    b.rejects
        .iter()
        .map(|r| (r.index, r.code.as_str()))
        .collect()
}

fn balanced(status: &LiveStatusDto) {
    let c = &status.counts;
    assert_eq!(c.received.0, c.accepted.0 + c.duplicates.0 + c.rejected.0);
    assert_eq!(
        c.accepted.0,
        1 + c.gps.0 + c.orientation.0 + c.motion.0 + c.screen.0
    );
}

#[test]
fn samples_need_a_hello_and_a_second_hello_must_match() {
    let mut s = first_fix();
    assert_eq!(s.status().phase, LivePhaseDto::AwaitingHello);
    let other_source = hello().replace(SOURCE, &"f".repeat(32));
    let b = batch(
        &mut s,
        &[
            site_fix(0, T0),
            hello(),
            hello(),
            other_source,
            motion(0, T0 + 1),
        ],
    );
    assert_eq!(codes(&b), [(0, "no_hello"), (3, "hello_conflict")]);
    assert_eq!((b.accepted, b.duplicates, b.rejected), (2, 1, 2));
    assert_eq!(b.status.phase, LivePhaseDto::AwaitingAnchor);
    assert_eq!(b.status.source.as_deref(), Some(SOURCE));
    assert_eq!(b.rejects[1].field.as_deref(), Some("source"));
    balanced(&b.status);
}

#[test]
fn duplicates_conflicts_reordering_and_late_samples() {
    let mut s = first_fix();
    let b = batch(
        &mut s,
        &[
            hello(),
            motion(1, T0 + 20_000),
            motion(1, T0 + 20_000),
            // Same sequence, different content.
            motion(1, T0 + 30_000),
            // Reordered sequence but newer acquisition: applied.
            motion(0, T0 + 40_000),
            // New sequence, older acquisition: late, kept in history.
            motion(2, T0 + 10_000),
            orientation(3, T0 + 50_000, true, [0.0, 0.0, 0.0, 1.0]),
            orientation(4, T0 + 50_000, false, [0.0, 0.0, 1.0, 0.0]),
        ],
    );
    assert_eq!(codes(&b), [(3, "conflicting_duplicate")]);
    assert_eq!((b.duplicates, b.late, b.accepted), (1, 2, 6));
    let motion: Vec<_> = s.history("motion").map(|r| (r.seq, r.late)).collect();
    assert_eq!(motion, [(1, false), (0, false), (2, true)]);
    // An equal timestamp is not newer: the first orientation stays current.
    assert_eq!(b.orientation.as_ref().unwrap().seq, U64String(3));
    assert!(b.orientation.as_ref().unwrap().absolute);
    assert_eq!(s.history("orientation").count(), 2);
    assert_eq!(s.history("unknown").count(), 0);
    // Two in-order samples 20 ms apart.
    assert!((b.status.motion_rate_hz.unwrap() - 50.0).abs() < 1e-9);
    balanced(&b.status);
}

#[test]
fn before_hello_and_outside_window_are_refused_without_effect() {
    let mut s = first_fix();
    let b = batch(
        &mut s,
        &[
            hello(),
            motion(0, T0 - 1),
            motion(SEQ_WINDOW + 10, T0 + 1),
            motion(9, T0 + 2),
            motion(10, T0 + 3),
        ],
    );
    assert_eq!(codes(&b), [(1, "before_hello"), (3, "outside_window")]);
    assert_eq!(b.rejects[0].field.as_deref(), Some("t_us"));
    // Refusals left no trace; the next sequence is accepted.
    let b = batch(&mut s, &[motion(SEQ_WINDOW + 11, T0 + 4)]);
    assert_eq!(b.rejected, 0);
    // The window slid: sequence 10 is no longer remembered and is refused.
    let b = batch(&mut s, &[motion(10, T0 + 3)]);
    assert_eq!(codes(&b), [(0, "outside_window")]);
    assert!(s.recent.len() <= usize::try_from(SEQ_WINDOW).unwrap() + 1);
    balanced(&s.status());
}

#[test]
fn positions_stay_unresolved_until_a_good_fix_anchors_the_scene() {
    let mut s = first_fix();
    let b = batch(
        &mut s,
        &[
            hello(),
            // Too inaccurate.
            gps(0, T0 + 100_000, 38.75, -98.35, Some(0.0), 20.5),
            // No ellipsoidal altitude.
            gps(1, T0 + 200_000, 38.75, -98.35, None, 3.0),
            // Accurate, but not a valid site anchor (|lat| > 85°).
            gps(2, T0 + 300_000, 86.0, 0.0, Some(0.0), 3.0),
        ],
    );
    assert_eq!(b.anchor, None);
    assert!(b.poses.is_empty());
    assert_eq!(b.status.phase, LivePhaseDto::AwaitingAnchor);
    assert_eq!(b.status.counts.unresolved, U64String(3));
    assert_eq!(b.status.state_hash, None);
    assert!(s.authority().is_none());

    // Exactly at the threshold anchors; later fixes resolve relative to it.
    let b = batch(
        &mut s,
        &[
            gps(
                3,
                T0 + 1_250_000,
                38.75,
                -98.35,
                Some(0.0),
                ANCHOR_MAX_H_ACC_M,
            ),
            gps(4, T0 + 2_000_000, 38.749, -98.351, Some(-12.5), 4.0),
        ],
    );
    let anchor = b.anchor.clone().unwrap();
    assert_eq!(anchor.origin, LiveAnchorOriginDto::FirstFix);
    assert_eq!(
        (
            anchor.longitude_deg,
            anchor.latitude_deg,
            anchor.ellipsoidal_height_m
        ),
        (-98.35, 38.75, 0.0)
    );
    assert_eq!(anchor.fix_seq, Some(U64String(3)));
    assert_eq!(anchor.fix_t_us, Some(U64String(T0 + 1_250_000)));
    assert_eq!(b.status.anchor, Some(anchor));
    assert_eq!(b.status.phase, LivePhaseDto::Anchored);
    let positions: Vec<_> = b.poses.iter().map(|p| p.position).collect();
    assert_eq!(
        positions,
        [
            PointMmDto {
                x_mm: 0,
                y_mm: 0,
                z_mm: 0
            },
            // Fixture from scripts/enu_reference.py: south-west and below.
            PointMmDto {
                x_mm: -86_931,
                y_mm: -111_010,
                z_mm: -12_502
            },
        ]
    );
    let ticks: Vec<_> = b.poses.iter().map(|p| p.tick.0).collect();
    assert_eq!(ticks, [12, 20]);
    // 20 m (95 %) is 8.171 m per axis; v_acc 3.92 m (95 %) is 2.0 m.
    assert_eq!(b.poses[0].sigma_mm, 8_171);
    assert_eq!(b.poses[0].vertical_sigma_mm, Some(2_000));
    assert_eq!(b.poses[1].sigma_mm, 1_634);
    let authority = s.authority().unwrap();
    assert_eq!(authority.store().tick(), 20);
    assert_eq!(authority.store().site().id().as_str(), LIVE_SITE_ID);
    assert_eq!(b.events, 2);
    assert_eq!(b.status.journal_events, U64String(2));
    assert_eq!(s.poses().len(), 2);
    balanced(&b.status);
}

#[test]
fn configured_anchor_resolves_the_first_fix_and_policy_is_validated() {
    let anchor = GeodeticAnchor::new(-98.35, 38.75, 0.0).unwrap();
    let mut s = LiveSession::new(AnchorPolicy::Configured(anchor)).unwrap();
    assert_eq!(s.status().phase, LivePhaseDto::AwaitingHello);
    assert_eq!(
        s.status().anchor.unwrap().origin,
        LiveAnchorOriginDto::Configured
    );
    // An inaccurate fix does not anchor, but it is placed.
    let b = batch(
        &mut s,
        &[hello(), gps(0, T0, 38.7505, -98.3485, Some(30.0), 50.0)],
    );
    assert_eq!(b.anchor, None);
    assert_eq!(
        b.poses[0].position,
        PointMmDto {
            x_mm: 130_395,
            y_mm: 55_507,
            z_mm: 29_998
        }
    );
    assert_eq!(b.poses[0].tick, U64String(0));
    assert_eq!(b.events, 0);
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            LiveSession::new(AnchorPolicy::FirstFix { max_h_acc_m: bad }).unwrap_err(),
            DomainError::OutOfRange {
                field: "anchor.max_h_acc_m"
            }
        );
    }
}

#[test]
fn late_fixes_do_not_move_the_platform_and_out_of_site_poses_are_refused() {
    let mut s = first_fix();
    let b = batch(
        &mut s,
        &[
            hello(),
            site_fix(0, T0 + 1_000_000),
            // Late: older than the newest fix.
            gps(1, T0 + 500_000, 38.7505, -98.3485, Some(30.0), 4.0),
            // About 1.1 km north: outside the live site.
            gps(2, T0 + 2_000_000, 38.76, -98.35, Some(0.0), 4.0),
            // σ above the 100 m scene limit.
            gps(3, T0 + 3_000_000, 38.75, -98.35, Some(0.0), 300.0),
        ],
    );
    assert_eq!(b.poses.len(), 1);
    assert_eq!(b.late, 1);
    let rejects: Vec<_> = b
        .pose_rejects
        .iter()
        .map(|r| (r.seq.0, r.code.as_str(), r.field.as_deref()))
        .collect();
    assert_eq!(
        rejects,
        [
            (2, "pose_rejected", Some("position")),
            (3, "pose_rejected", Some("uncertainty.sigma")),
        ]
    );
    assert_eq!(b.status.counts.pose_rejected, U64String(2));
    let gps: Vec<_> = s.history("gps").map(|r| (r.seq, r.late)).collect();
    assert_eq!(gps, [(0, false), (1, true), (2, false), (3, false)]);
    assert_eq!(
        s.poses().next().unwrap().position,
        PointMmDto {
            x_mm: 0,
            y_mm: 0,
            z_mm: 0
        }
    );
    balanced(&b.status);
}

#[test]
fn orientation_pairs_within_the_window_through_the_camera_transform() {
    let mut s = first_fix();
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let b = batch(
        &mut s,
        &[
            hello(),
            // Device flat, screen up, top edge north: identity T_enu_from_device.
            orientation(0, T0 + 1_000_000, true, [0.0, 0.0, 0.0, 1.0]),
            site_fix(1, T0 + 1_000_000 + ORIENTATION_PAIR_US),
            site_fix(2, T0 + 1_000_001 + 2 * ORIENTATION_PAIR_US),
            // Upright portrait facing north: +90° about east.
            orientation(3, T0 + 2_000_000, false, [h, 0.0, 0.0, h]),
            site_fix(4, T0 + 2_100_000),
        ],
    );
    let paired: Vec<_> = b
        .poses
        .iter()
        .map(|p| p.orientation.as_ref().map(|o| o.seq.0))
        .collect();
    assert_eq!(paired, [Some(0), None, Some(3)]);
    let flat = b.poses[0].orientation.as_ref().unwrap();
    // Camera forward is device −z: straight down.
    let forward = rotate(flat.camera_xyzw, [0.0, 0.0, 1.0]);
    close(forward, [0.0, 0.0, -1.0]);
    let upright = b.orientation.as_ref().unwrap();
    assert!(!upright.absolute);
    // Upright: camera looks along the device's back, i.e. north, with
    // image down pointing down.
    close(
        rotate(upright.camera_xyzw, [0.0, 0.0, 1.0]),
        [0.0, 1.0, 0.0],
    );
    close(
        rotate(upright.camera_xyzw, [0.0, 1.0, 0.0]),
        [0.0, 0.0, -1.0],
    );
    close(
        rotate(upright.camera_xyzw, [1.0, 0.0, 0.0]),
        [1.0, 0.0, 0.0],
    );
}

fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let [x, y, z, w] = q;
    Quaternion::from_xyzw(x, y, z, w)
        .unwrap()
        .rotate(v)
        .unwrap()
}

fn close(a: [f64; 3], b: [f64; 3]) {
    for i in 0..3 {
        assert!((a[i] - b[i]).abs() < 1e-9, "{a:?} vs {b:?}");
    }
}

#[test]
fn oversized_batches_are_refused_whole() {
    let mut s = first_fix();
    let messages = vec![hello(); MAX_BATCH + 1];
    let LiveIngestEventDto::Error { code, message } = s.push_batch(&messages) else {
        panic!("expected an error");
    };
    assert_eq!(code, LiveBatchErrorCode::BatchTooLarge);
    assert!(message.contains("257"));
    assert_eq!(s.status().counts, LiveCountsDto::default());
    let b = batch(&mut s, &vec![hello(); MAX_BATCH]);
    assert_eq!((b.processed, b.accepted, b.duplicates), (256, 1, 255));
}

#[test]
fn a_full_journal_stops_processing_and_later_batches() {
    let mut s = LiveSession::with_journal_limit(AnchorPolicy::default(), 1).unwrap();
    let b = batch(
        &mut s,
        &[
            hello(),
            site_fix(0, T0 + 100_000),
            motion(1, T0 + 150_000),
            orientation(2, T0 + 200_000, true, [0.0, 0.0, 0.0, 1.0]),
            motion(3, T0 + 300_000),
        ],
    );
    assert_eq!(b.stopped, Some(LiveRejectCode::JournalFull));
    assert_eq!(b.processed, 4);
    assert_eq!(b.events, 1);
    let b = batch(&mut s, &[motion(4, T0 + 400_000)]);
    assert_eq!(
        (b.processed, b.stopped),
        (0, Some(LiveRejectCode::JournalFull))
    );
    assert_eq!(s.history("motion").count(), 1);
}

#[test]
fn history_and_pose_logs_are_bounded() {
    let mut s = LiveSession::new(AnchorPolicy::Configured(
        GeodeticAnchor::new(-98.35, 38.75, 0.0).unwrap(),
    ))
    .unwrap();
    batch(&mut s, &[hello()]);
    let mut seq = 0;
    for chunk in 0..4u64 {
        let messages: Vec<String> = (0..200u64)
            .map(|i| {
                seq += 1;
                let t = T0 + (chunk * 200 + i) * 10_000;
                if i % 2 == 0 {
                    motion(seq, t)
                } else {
                    site_fix(seq, t)
                }
            })
            .collect();
        let b = batch(&mut s, &messages);
        assert_eq!(b.rejected, 0);
    }
    assert_eq!(s.history("motion").count(), 400);
    assert_eq!(s.history("gps").count(), 400);
    assert_eq!(s.poses().len(), POSE_LOG_LIMIT);
    for _ in 0..3 {
        let messages: Vec<String> = (0..200u64)
            .map(|i| {
                seq += 1;
                motion(seq, T0 + 10_000_000 + seq * 1000 + i)
            })
            .collect();
        batch(&mut s, &messages);
    }
    assert_eq!(s.history("motion").count(), HISTORY_LIMIT);
    assert_eq!(s.status().counts.poses, U64String(400));
}

#[test]
fn splitting_a_stream_into_batches_does_not_change_the_outcome() {
    let stream = fixture("valid.jsonl");
    let mut whole = first_fix();
    batch(&mut whole, &stream);
    let mut single = first_fix();
    for line in &stream {
        batch(&mut single, std::slice::from_ref(line));
    }
    assert_eq!(whole.status(), single.status());
    assert_eq!(
        whole.authority().unwrap().journal(),
        single.authority().unwrap().journal()
    );
    assert!(whole.poses().eq(single.poses()));
}

fn fixture(name: &str) -> Vec<String> {
    let text = match name {
        "valid.jsonl" => include_str!("../../../../../fixtures/live-sensors-v1/valid.jsonl"),
        _ => include_str!("../../../../../fixtures/live-sensors-v1/invalid.jsonl"),
    };
    text.lines().map(str::to_owned).collect()
}

/// The checked-in expected outcomes are what this build produces; the
/// browser WASM check compares against the same file.
#[test]
fn fixtures_match_their_expected_outcomes() {
    let expected: Value = serde_json::from_str(include_str!(
        "../../../../../fixtures/live-sensors-v1/expected.json"
    ))
    .unwrap();
    for (name, key) in [("valid.jsonl", "valid"), ("invalid.jsonl", "invalid")] {
        let mut s = first_fix();
        let got = serde_json::to_value(s.push_batch(&fixture(name))).unwrap();
        assert_eq!(got, expected[key], "{name}");
    }
}

fn arbitrary_message() -> impl Strategy<Value = String> {
    let seq = 0u64..64;
    let t = T0 - 50_000..T0 + 5_000_000;
    prop_oneof![
        Just(hello()),
        (seq.clone(), t.clone()).prop_map(|(s, t)| motion(s, t)),
        (seq.clone(), t.clone(), any::<bool>()).prop_map(|(s, t, a)| orientation(
            s,
            t,
            a,
            [0.0, 0.0, 0.0, 1.0]
        )),
        (
            seq.clone(),
            t.clone(),
            -0.01f64..0.01,
            -0.01f64..0.01,
            1.0f64..40.0
        )
            .prop_map(|(s, t, dlat, dlon, acc)| gps(
                s,
                t,
                38.75 + dlat,
                -98.35 + dlon,
                Some(1.0),
                acc
            )),
        ".{0,40}",
    ]
}

proptest! {
    #[test]
    fn any_stream_keeps_counters_balanced_and_is_deterministic(
        messages in prop::collection::vec(arbitrary_message(), 0..80),
    ) {
        let mut a = first_fix();
        let first = a.push_batch(&messages);
        let mut b = first_fix();
        prop_assert_eq!(&first, &b.push_batch(&messages));
        let status = a.status();
        let c = &status.counts;
        prop_assert_eq!(c.received.0, c.accepted.0 + c.duplicates.0 + c.rejected.0);
        prop_assert!(c.poses.0 + c.unresolved.0 + c.pose_rejected.0 <= c.gps.0);
        if let Some(authority) = a.authority() {
            // The clock never runs backwards and replay rebuilds the state.
            let ticks: Vec<u64> = authority
                .journal()
                .iter()
                .map(|e| e.tick)
                .collect();
            prop_assert!(ticks.windows(2).all(|w| w[0] < w[1]));
            let rebuilt = authority.replay_to(authority.store().last_sequence()).unwrap();
            prop_assert_eq!(rebuilt.state_hash(), authority.store().state_hash());
        }
    }
}

fn screen(seq: u64, t_us: u64, angle: u64) -> String {
    json!({"v":1,"kind":"screen","seq":seq.to_string(),"t_us":t_us.to_string(),"angle_deg":angle})
        .to_string()
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-12)
}

#[test]
fn camera_transform_follows_screen_rotation() {
    let image_axes = |angle| {
        let [x, y, z, w] = device_from_camera_xyzw(angle);
        let q = Quaternion::from_xyzw(x, y, z, w).unwrap();
        let r = |v| q.rotate(v).unwrap();
        (r([1.0, 0.0, 0.0]), r([0.0, 1.0, 0.0]), r([0.0, 0.0, 1.0]))
    };
    assert_eq!(device_from_camera_xyzw(0), DEVICE_FROM_CAMERA_XYZW);
    // Portrait: image right = device x, image down = -device y.
    let (right, down, forward) = image_axes(0);
    assert!(near(right, [1.0, 0.0, 0.0]) && near(down, [0.0, -1.0, 0.0]));
    assert!(near(forward, [0.0, 0.0, -1.0]));
    // Screen content rotated 90 degrees (phone turned counter-clockwise, top
    // to the left): world up is device +x, so image down = -device x and
    // image right = -device y.
    let (right, down, forward) = image_axes(90);
    assert!(near(right, [0.0, -1.0, 0.0]) && near(down, [-1.0, 0.0, 0.0]));
    assert!(near(forward, [0.0, 0.0, -1.0]));
    let (right, down, _) = image_axes(180);
    assert!(near(right, [-1.0, 0.0, 0.0]) && near(down, [0.0, 1.0, 0.0]));
    let (right, down, _) = image_axes(270);
    assert!(near(right, [0.0, 1.0, 0.0]) && near(down, [1.0, 0.0, 0.0]));
}

#[test]
fn orientation_uses_newest_in_order_screen_angle() {
    let mut s = first_fix();
    let q = [0.0, 0.0, 0.0, 1.0];
    let b = batch(&mut s, &[hello(), orientation(0, T0 + 10, true, q)]);
    let o = b.orientation.unwrap();
    assert_eq!((o.screen_angle_deg, o.screen_reported), (0, false));
    assert_eq!(o.camera_xyzw, DEVICE_FROM_CAMERA_XYZW);
    let b = batch(
        &mut s,
        &[
            screen(1, T0 + 20, 90),
            screen(2, T0 + 15, 270), // late: history only
            orientation(3, T0 + 30, true, q),
        ],
    );
    assert!(codes(&b).is_empty());
    assert_eq!(b.late, 1);
    let o = b.orientation.unwrap();
    assert_eq!((o.screen_angle_deg, o.screen_reported), (90, true));
    assert_eq!(o.camera_xyzw, device_from_camera_xyzw(90));
    assert_eq!(s.history("screen").count(), 2);
    let status = s.status();
    assert_eq!(status.counts.screen.0, 2);
    assert_eq!(status.camera_transform_version, 2);
    balanced(&status);
}
