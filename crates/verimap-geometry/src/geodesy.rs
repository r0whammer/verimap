//! WGS84 geodesy in `f64`: geodetic ↔ Earth-centred, Earth-fixed (ECEF) ↔
//! a local east-north-up (ENU) frame at an anchor.
//!
//! Heights are **ellipsoidal** (metres above the WGS84 ellipsoid), never
//! mean sea level or height above ground. ENU is right-handed: x east,
//! y north, z up, metres from the anchor. See docs/coordinates.md.

use crate::GeometryError;

/// WGS84 semi-major axis, metres.
pub const WGS84_A_M: f64 = 6_378_137.0;
/// WGS84 flattening.
pub const WGS84_F: f64 = 1.0 / 298.257_223_563;
/// WGS84 first eccentricity squared, `f (2 − f)`.
pub const WGS84_E2: f64 = WGS84_F * (2.0 - WGS84_F);

/// Lowest accepted ellipsoidal height, metres (below the deepest trench).
pub const MIN_ELLIPSOIDAL_HEIGHT_M: f64 = -12_000.0;
/// Highest accepted ellipsoidal height, metres.
pub const MAX_ELLIPSOIDAL_HEIGHT_M: f64 = 100_000.0;

/// A validated WGS84 position: finite, longitude in [−180, 180] degrees,
/// latitude in [−90, 90] degrees, ellipsoidal height in
/// [[`MIN_ELLIPSOIDAL_HEIGHT_M`], [`MAX_ELLIPSOIDAL_HEIGHT_M`]].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wgs84Position {
    longitude_deg: f64,
    latitude_deg: f64,
    ellipsoidal_height_m: f64,
}

impl Wgs84Position {
    /// Validates the three components. A non-finite value is reported
    /// before any range check.
    pub fn new(
        longitude_deg: f64,
        latitude_deg: f64,
        ellipsoidal_height_m: f64,
    ) -> Result<Self, GeometryError> {
        for (field, v) in [
            ("longitude_deg", longitude_deg),
            ("latitude_deg", latitude_deg),
            ("ellipsoidal_height_m", ellipsoidal_height_m),
        ] {
            if !v.is_finite() {
                return Err(GeometryError::NonFinite { field });
            }
        }
        if !(-180.0..=180.0).contains(&longitude_deg) {
            return Err(GeometryError::OutOfRange {
                field: "longitude_deg",
            });
        }
        if !(-90.0..=90.0).contains(&latitude_deg) {
            return Err(GeometryError::OutOfRange {
                field: "latitude_deg",
            });
        }
        if !(MIN_ELLIPSOIDAL_HEIGHT_M..=MAX_ELLIPSOIDAL_HEIGHT_M).contains(&ellipsoidal_height_m) {
            return Err(GeometryError::OutOfRange {
                field: "ellipsoidal_height_m",
            });
        }
        Ok(Self {
            longitude_deg,
            latitude_deg,
            ellipsoidal_height_m,
        })
    }

    /// Longitude, degrees east.
    pub fn longitude_deg(self) -> f64 {
        self.longitude_deg
    }

    /// Latitude, degrees north.
    pub fn latitude_deg(self) -> f64 {
        self.latitude_deg
    }

    /// Height above the WGS84 ellipsoid, metres.
    pub fn ellipsoidal_height_m(self) -> f64 {
        self.ellipsoidal_height_m
    }

    /// ECEF coordinates, metres.
    pub fn to_ecef(self) -> [f64; 3] {
        let (sin_lat, cos_lat) = self.latitude_deg.to_radians().sin_cos();
        let (sin_lon, cos_lon) = self.longitude_deg.to_radians().sin_cos();
        let n = prime_vertical_radius(sin_lat);
        let h = self.ellipsoidal_height_m;
        [
            (n + h) * cos_lat * cos_lon,
            (n + h) * cos_lat * sin_lon,
            (n * (1.0 - WGS84_E2) + h) * sin_lat,
        ]
    }

    /// The geodetic position of ECEF `xyz` (metres). Iterates a fixed
    /// number of times; at the accepted heights the result is converged far
    /// below a millimetre. The height formula stays finite at the poles.
    pub fn from_ecef(xyz: [f64; 3]) -> Result<Self, GeometryError> {
        let [x, y, z] = crate::quat::finite_point(xyz)?;
        let p = x.hypot(y);
        let longitude = y.atan2(x);
        let mut latitude = z.atan2(p * (1.0 - WGS84_E2));
        let mut height = 0.0;
        for _ in 0..8 {
            let (sin_lat, cos_lat) = latitude.sin_cos();
            let n = prime_vertical_radius(sin_lat);
            height = p * cos_lat + z * sin_lat - WGS84_A_M * WGS84_A_M / n;
            latitude = z.atan2(p * (1.0 - WGS84_E2 * n / (n + height)));
        }
        Self::new(longitude.to_degrees(), latitude.to_degrees(), height)
    }
}

fn prime_vertical_radius(sin_lat: f64) -> f64 {
    WGS84_A_M / (1.0 - WGS84_E2 * sin_lat * sin_lat).sqrt()
}

/// A local ENU frame whose origin is an immutable WGS84 anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnuFrame {
    origin: Wgs84Position,
    origin_ecef: [f64; 3],
    sin_lat: f64,
    cos_lat: f64,
    sin_lon: f64,
    cos_lon: f64,
}

impl EnuFrame {
    /// The ENU frame at `origin`.
    pub fn at(origin: Wgs84Position) -> Self {
        let (sin_lat, cos_lat) = origin.latitude_deg.to_radians().sin_cos();
        let (sin_lon, cos_lon) = origin.longitude_deg.to_radians().sin_cos();
        Self {
            origin,
            origin_ecef: origin.to_ecef(),
            sin_lat,
            cos_lat,
            sin_lon,
            cos_lon,
        }
    }

    /// The anchor.
    pub fn origin(&self) -> Wgs84Position {
        self.origin
    }

    /// East, north, up metres of `p` from the origin.
    pub fn enu_from_geodetic(&self, p: Wgs84Position) -> Result<[f64; 3], GeometryError> {
        let [x, y, z] = p.to_ecef();
        let [x0, y0, z0] = self.origin_ecef;
        let (dx, dy, dz) = (x - x0, y - y0, z - z0);
        let e = -self.sin_lon * dx + self.cos_lon * dy;
        let n = -self.sin_lat * self.cos_lon * dx - self.sin_lat * self.sin_lon * dy
            + self.cos_lat * dz;
        let u =
            self.cos_lat * self.cos_lon * dx + self.cos_lat * self.sin_lon * dy + self.sin_lat * dz;
        crate::quat::finite_point([e, n, u])
    }

    /// The geodetic position of ENU `enu` metres from the origin.
    pub fn geodetic_from_enu(&self, enu: [f64; 3]) -> Result<Wgs84Position, GeometryError> {
        let [e, n, u] = crate::quat::finite_point(enu)?;
        let dx =
            -self.sin_lon * e - self.sin_lat * self.cos_lon * n + self.cos_lat * self.cos_lon * u;
        let dy =
            self.cos_lon * e - self.sin_lat * self.sin_lon * n + self.cos_lat * self.sin_lon * u;
        let dz = self.cos_lat * n + self.sin_lat * u;
        let [x0, y0, z0] = self.origin_ecef;
        Wgs84Position::from_ecef([x0 + dx, y0 + dy, z0 + dz])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(lon: f64, lat: f64, h: f64) -> Wgs84Position {
        Wgs84Position::new(lon, lat, h).unwrap()
    }

    fn close(a: [f64; 3], b: [f64; 3], tol: f64) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() <= tol, "axis {i}: {a:?} vs {b:?}");
        }
    }

    #[test]
    fn validates_ranges_and_reports_non_finite_first() {
        assert!(Wgs84Position::new(-180.0, -90.0, MIN_ELLIPSOIDAL_HEIGHT_M).is_ok());
        assert!(Wgs84Position::new(180.0, 90.0, MAX_ELLIPSOIDAL_HEIGHT_M).is_ok());
        for (lon, lat, h, field) in [
            (f64::NAN, 100.0, 0.0, "longitude_deg"),
            (0.0, f64::INFINITY, 0.0, "latitude_deg"),
            (0.0, 0.0, f64::NEG_INFINITY, "ellipsoidal_height_m"),
        ] {
            assert_eq!(
                Wgs84Position::new(lon, lat, h),
                Err(GeometryError::NonFinite { field })
            );
        }
        for (lon, lat, h, field) in [
            (180.000_001, 0.0, 0.0, "longitude_deg"),
            (0.0, -90.000_001, 0.0, "latitude_deg"),
            (
                0.0,
                0.0,
                MAX_ELLIPSOIDAL_HEIGHT_M + 0.1,
                "ellipsoidal_height_m",
            ),
            (
                0.0,
                0.0,
                MIN_ELLIPSOIDAL_HEIGHT_M - 0.1,
                "ellipsoidal_height_m",
            ),
        ] {
            let err = Wgs84Position::new(lon, lat, h).unwrap_err();
            assert_eq!(err, GeometryError::OutOfRange { field });
            assert!(err.to_string().contains(field));
        }
        let p = pos(1.5, -2.5, 3.5);
        assert_eq!(
            (
                p.longitude_deg(),
                p.latitude_deg(),
                p.ellipsoidal_height_m()
            ),
            (1.5, -2.5, 3.5)
        );
    }

    #[test]
    fn ecef_matches_closed_form_reference_points() {
        // Equator, prime meridian: (a, 0, 0). Pole: (0, 0, b), b = a (1 − f).
        close(pos(0.0, 0.0, 0.0).to_ecef(), [WGS84_A_M, 0.0, 0.0], 1e-9);
        close(
            pos(90.0, 0.0, 100.0).to_ecef(),
            [0.0, WGS84_A_M + 100.0, 0.0],
            1e-6,
        );
        let b = WGS84_A_M * (1.0 - WGS84_F);
        close(pos(0.0, 90.0, 0.0).to_ecef(), [0.0, 0.0, b], 1e-6);
        close(pos(0.0, -90.0, 10.0).to_ecef(), [0.0, 0.0, -b - 10.0], 1e-6);
        // Independently computed in Python (float64) from the same WGS84
        // constants: the demo site anchor and a point south-west of it.
        close(
            pos(-98.35, 38.75, 0.0).to_ecef(),
            [
                -723_302.280_727_039,
                -4_927_947.222_955_087,
                3_970_710.642_192_496,
            ],
            1e-6,
        );
    }

    #[test]
    fn enu_matches_independent_fixtures_including_negative_axes() {
        let equator = EnuFrame::at(pos(0.0, 0.0, 0.0));
        // One millidegree of longitude at the equator spans a·π/180000 m.
        // One millidegree of latitude spans the meridian radius
        // a (1 − e²) · π/180000 m (to first order). Both are independent
        // of the ECEF rotation used here.
        let east = WGS84_A_M * std::f64::consts::PI / 180_000.0;
        let north = WGS84_A_M * (1.0 - WGS84_E2) * std::f64::consts::PI / 180_000.0;
        close(
            equator.enu_from_geodetic(pos(0.001, 0.0, 0.0)).unwrap(),
            [east, 0.0, 0.0],
            1e-3,
        );
        close(
            equator.enu_from_geodetic(pos(0.0, -0.001, 0.0)).unwrap(),
            [0.0, -north, 0.0],
            1e-3,
        );
        let site = EnuFrame::at(pos(-98.35, 38.75, 0.0));
        assert_eq!(site.origin(), pos(-98.35, 38.75, 0.0));
        close(
            site.enu_from_geodetic(pos(-98.35, 38.75, 0.0)).unwrap(),
            [0.0, 0.0, 0.0],
            1e-9,
        );
        // Python float64 fixtures (see docs/live-ingest.md): south-west and
        // below the anchor, then north-east and above it.
        close(
            site.enu_from_geodetic(pos(-98.351, 38.749, -12.5)).unwrap(),
            [-86.931_458_251, -111.010_012_759, -12.501_560_384],
            1e-6,
        );
        close(
            site.enu_from_geodetic(pos(-98.3485, 38.7505, 30.0))
                .unwrap(),
            [130.395_326_482, 55.506_690_196, 29.998_426_650],
            1e-6,
        );
    }

    #[test]
    fn round_trips_and_rejects_non_finite() {
        let frame = EnuFrame::at(pos(151.2, -33.86, 40.0));
        for enu in [
            [0.0, 0.0, 0.0],
            [-950.0, 420.25, -3.5],
            [1_000.0, -1_000.0, 200.0],
        ] {
            let back = frame
                .enu_from_geodetic(frame.geodetic_from_enu(enu).unwrap())
                .unwrap();
            close(back, enu, 1e-6);
        }
        assert_eq!(
            frame.geodetic_from_enu([f64::NAN, 0.0, 0.0]),
            Err(GeometryError::NonFinite { field: "point.x" })
        );
        assert_eq!(
            Wgs84Position::from_ecef([0.0, f64::INFINITY, 0.0]),
            Err(GeometryError::NonFinite { field: "point.y" })
        );
        // Far outside the accepted heights.
        assert_eq!(
            Wgs84Position::from_ecef([WGS84_A_M + 200_000.0, 0.0, 0.0]),
            Err(GeometryError::OutOfRange {
                field: "ellipsoidal_height_m"
            })
        );
        // The Earth's centre has no geodetic latitude.
        assert!(matches!(
            Wgs84Position::from_ecef([0.0, 0.0, 0.0]),
            Err(GeometryError::NonFinite { .. })
        ));
        let pole = Wgs84Position::from_ecef(pos(10.0, 90.0, 5.0).to_ecef()).unwrap();
        assert!((pole.latitude_deg() - 90.0).abs() < 1e-9);
        assert!((pole.ellipsoidal_height_m() - 5.0).abs() < 1e-6);
    }
}

#[cfg(test)]
mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn geodetic_ecef_round_trip(
            lon in -180.0f64..=180.0,
            lat in -89.9f64..=89.9,
            h in -500.0f64..9_000.0,
        ) {
            let p = Wgs84Position::new(lon, lat, h).unwrap();
            let back = Wgs84Position::from_ecef(p.to_ecef()).unwrap();
            prop_assert!((back.latitude_deg() - lat).abs() < 1e-9);
            prop_assert!((back.ellipsoidal_height_m() - h).abs() < 1e-6);
            // Longitude wraps at ±180°.
            let dlon = (back.longitude_deg() - lon).rem_euclid(360.0);
            prop_assert!(dlon < 1e-9 || dlon > 360.0 - 1e-9);
        }

        #[test]
        fn enu_round_trip_near_any_anchor(
            lon in -179.0f64..179.0,
            lat in -85.0f64..=85.0,
            h in -100.0f64..3_000.0,
            enu in prop::array::uniform3(-2_000.0f64..2_000.0),
        ) {
            let frame = EnuFrame::at(Wgs84Position::new(lon, lat, h).unwrap());
            let p = frame.geodetic_from_enu(enu).unwrap();
            let back = frame.enu_from_geodetic(p).unwrap();
            for i in 0..3 {
                prop_assert!((back[i] - enu[i]).abs() < 1e-6, "{back:?} vs {enu:?}");
            }
        }
    }
}
