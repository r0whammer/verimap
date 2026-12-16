# Independent float64 WGS84 reference for the ENU fixtures in
# crates/verimap-geometry/src/geodesy.rs (written separately from the Rust
# code). Run: python3 scripts/enu_reference.py
import math
a = 6378137.0; f = 1/298.257223563; e2 = f*(2-f)
def ecef(lon, lat, h):
    la, lo = math.radians(lat), math.radians(lon)
    N = a/math.sqrt(1-e2*math.sin(la)**2)
    return ((N+h)*math.cos(la)*math.cos(lo), (N+h)*math.cos(la)*math.sin(lo), (N*(1-e2)+h)*math.sin(la))
def enu(anchor, p):
    x0 = ecef(*anchor); x = ecef(*p)
    d = [x[i]-x0[i] for i in range(3)]
    lo, la = math.radians(anchor[0]), math.radians(anchor[1])
    # rotation matrix rows
    R = [[-math.sin(lo), math.cos(lo), 0],
         [-math.sin(la)*math.cos(lo), -math.sin(la)*math.sin(lo), math.cos(la)],
         [math.cos(la)*math.cos(lo), math.cos(la)*math.sin(lo), math.sin(la)]]
    return [sum(R[r][c]*d[c] for c in range(3)) for r in range(3)]
print("anchor ecef", ["%.9f" % v for v in ecef(-98.35, 38.75, 0)])
A = (-98.35, 38.75, 0.0)
for p in [(-98.351, 38.749, -12.5), (-98.3485, 38.7505, 30.0)]:
    print(p, ["%.9f" % v for v in enu(A, p)])
import sys
for p in [(-98.3505, 38.7495, 1.0)]:
    print(p, ["%.9f" % v for v in enu(A, p)])
