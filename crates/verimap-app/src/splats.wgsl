// Draws every splat as a rectangle that fits its outline on the screen and
// fades out from its middle. The rectangles arrive sorted, farthest first.
//
// Only plain arithmetic is used: phone drivers have bugs in compute shaders
// and in the built-in functions that unpack bytes.

struct View {
    eye: vec3<f32>,
    // Pixels that one unit covers at a distance of one unit.
    focal: f32,
    right: vec3<f32>,
    near: f32,
    up: vec3<f32>,
    // Standard deviations drawn around the middle of a splat.
    reach: f32,
    forward: vec3<f32>,
    // Detail of the direction-dependent color, 0 to 3.
    shading: u32,
    size: vec2<f32>,
}

struct Splat {
    x: f32,
    y: f32,
    z: f32,
    // Red, green, blue and opacity, one byte each, red lowest.
    color: u32,
    // Covariance: xx, xy, xz, yy, yz, zz.
    xx: f32,
    xy: f32,
    xz: f32,
    yy: f32,
    yz: f32,
    zz: f32,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<storage, read> splats: array<Splat>;
// Direction-dependent color: 15 signed (red, green, blue) triples in 12 words.
@group(0) @binding(2) var<storage, read> shades: array<u32>;

struct Corner {
    @builtin(position) position: vec4<f32>,
    // Distance from the middle in standard deviations.
    @location(0) from_middle: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn corner(@builtin(vertex_index) number: u32, @location(0) index: u32) -> Corner {
    var out: Corner;
    // Outside the picture, for splats that are not drawn.
    out.position = vec4(0.0, 0.0, 2.0, 1.0);

    let splat = splats[index];
    let offset = vec3(splat.x, splat.y, splat.z) - view.eye;
    let depth = dot(offset, view.forward);
    if depth <= view.near {
        return out;
    }
    let middle = vec2(dot(offset, view.right), dot(offset, view.up)) / depth;

    // How a point near the middle moves on the screen, in pixels per unit.
    let across = (view.right - middle.x * view.forward) * view.focal / depth;
    let upward = (view.up - middle.y * view.forward) * view.focal / depth;
    let covariance = mat3x3(
        splat.xx, splat.xy, splat.xz,
        splat.xy, splat.yy, splat.yz,
        splat.xz, splat.yz, splat.zz,
    );
    let by_across = covariance * across;
    let xx = dot(across, by_across);
    let xy = dot(upward, by_across);
    let yy = dot(upward, covariance * upward);

    // The two axes of the outline. Very thin splats keep a visible width.
    let mean = (xx + yy) * 0.5;
    let difference = length(vec2((xx - yy) * 0.5, xy));
    let long = min(sqrt(max(mean + difference, 0.1)) * view.reach, 2048.0);
    let short = min(sqrt(max(mean - difference, 0.1)) * view.reach, 2048.0);
    var axis = vec2(1.0, 0.0);
    if abs(xy) > 1e-4 * mean {
        axis = normalize(vec2(xy, mean + difference - xx));
    } else if yy > xx {
        axis = vec2(0.0, 1.0);
    }

    let side = vec2(f32(number & 1u), f32(number >> 1u)) * 2.0 - 1.0;
    let pixels = middle * view.focal
        + axis * (side.x * long)
        + vec2(-axis.y, axis.x) * (side.y * short);
    out.position = vec4(pixels * 2.0 / view.size, 0.5, 1.0);
    out.from_middle = side * view.reach;
    var color = base_color(splat.color);
    color = vec4(max(color.rgb + shade(index, normalize(offset)), vec3(0.0)), color.a);
    out.color = color;
    return out;
}

@fragment
fn fill(in: Corner) -> @location(0) vec4<f32> {
    let distance = dot(in.from_middle, in.from_middle);
    if distance > view.reach * view.reach {
        discard;
    }
    let opacity = in.color.a * exp(-0.5 * distance);
    return vec4(in.color.rgb * opacity, opacity);
}

fn base_color(bytes: u32) -> vec4<f32> {
    return vec4(
        f32(bytes & 255u),
        f32((bytes >> 8u) & 255u),
        f32((bytes >> 16u) & 255u),
        f32(bytes >> 24u),
    ) / 255.0;
}

// One signed byte of a splat's direction-dependent color, as -1 to 1.
fn shade_byte(start: u32, byte: u32) -> f32 {
    let word = shades[start + (byte >> 2u)];
    return f32(i32(word << (24u - 8u * (byte & 3u))) >> 24u) / 127.0;
}

fn shade_color(start: u32, number: u32) -> vec3<f32> {
    let byte = number * 3u;
    return vec3(
        shade_byte(start, byte),
        shade_byte(start, byte + 1u),
        shade_byte(start, byte + 2u),
    );
}

// Spherical harmonics in the order and with the signs that training tools use.
fn shade(index: u32, direction: vec3<f32>) -> vec3<f32> {
    var sum = vec3(0.0);
    if view.shading == 0u {
        return sum;
    }
    let start = index * 12u;
    let x = direction.x;
    let y = direction.y;
    let z = direction.z;
    sum += shade_color(start, 0u) * (-0.4886025 * y);
    sum += shade_color(start, 1u) * (0.4886025 * z);
    sum += shade_color(start, 2u) * (-0.4886025 * x);
    if view.shading == 1u {
        return sum;
    }
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    sum += shade_color(start, 3u) * (1.0925484 * x * y);
    sum += shade_color(start, 4u) * (-1.0925484 * y * z);
    sum += shade_color(start, 5u) * (0.3153916 * (2.0 * zz - xx - yy));
    sum += shade_color(start, 6u) * (-1.0925484 * x * z);
    sum += shade_color(start, 7u) * (0.5462742 * (xx - yy));
    if view.shading == 2u {
        return sum;
    }
    sum += shade_color(start, 8u) * (-0.5900436 * y * (3.0 * xx - yy));
    sum += shade_color(start, 9u) * (2.8906114 * x * y * z);
    sum += shade_color(start, 10u) * (-0.4570458 * y * (4.0 * zz - xx - yy));
    sum += shade_color(start, 11u) * (0.3731763 * z * (2.0 * zz - 3.0 * xx - 3.0 * yy));
    sum += shade_color(start, 12u) * (-0.4570458 * x * (4.0 * zz - xx - yy));
    sum += shade_color(start, 13u) * (1.4453057 * z * (xx - yy));
    sum += shade_color(start, 14u) * (-0.5900436 * x * (xx - 3.0 * yy));
    return sum;
}
