// GPanoR EWA LanczosSharp remap. This is a compute-shader port of the CPU
// reference: per-output-pixel fisheye geometry, a finite-difference Jacobian,
// the source extent loop and renormalised in-source tap weights. The weight
// kernel is sampled from a high-resolution LUT generated from the CPU kernel.

struct Params {
    // source width, source height, output width, output height
    a: vec4<f32>,
    // canvas width, canvas height, output scale (px/rad), crop left
    b: vec4<f32>,
    // crop top, source center u, source center v, source focal (px)
    c: vec4<f32>,
    // EWA support, EWA blur, source colour LUT grid (N - 1), unused
    d: vec4<f32>,
    // source window origin x, origin y, width, height
    e: vec4<f32>,
    // output tile origin x, origin y, unused, unused
    f: vec4<f32>,
}

@group(0) @binding(0) var<storage, read> source_pixels: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_pixels: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var<storage, read> ewa_lut: array<f32>;
@group(0) @binding(4) var<storage, read> colour_lut: array<f32>;

const EWA_LUT_SIZE: u32 = 4096u;

const BAYER: array<u32, 64> = array<u32, 64>(
    0u, 32u, 8u, 40u, 2u, 34u, 10u, 42u,
    48u, 16u, 56u, 24u, 50u, 18u, 58u, 26u,
    12u, 44u, 4u, 36u, 14u, 46u, 6u, 38u,
    60u, 28u, 52u, 20u, 62u, 30u, 54u, 22u,
    3u, 35u, 11u, 43u, 1u, 33u, 9u, 41u,
    51u, 19u, 59u, 27u, 49u, 17u, 57u, 25u,
    15u, 47u, 7u, 39u, 13u, 45u, 5u, 37u,
    63u, 31u, 55u, 23u, 61u, 29u, 53u, 21u
);

fn lens_at(gx: f32, gy: f32) -> vec2<f32> {
    let lon = (gx - params.b.x * 0.5) / params.b.z;
    let lat = -(gy - params.b.y * 0.5) / params.b.z;
    let sin_lat = sin(lat);
    let cos_lat = cos(lat);
    let sin_lon = sin(lon);
    let cos_lon = cos(lon);
    let ray = vec3<f32>(cos_lat * sin_lon, sin_lat, cos_lat * cos_lon);
    let theta = acos(clamp(ray.z, -1.0, 1.0));
    let radial = sqrt(ray.x * ray.x + ray.y * ray.y);
    if (radial < 1e-15) {
        return vec2<f32>(params.c.y, params.c.z);
    }
    let r = params.c.w * theta;
    return vec2<f32>(
        params.c.y + r * ray.x / radial,
        params.c.z - r * ray.y / radial
    );
}

fn colour_lut_value(r: u32, g: u32, b: u32) -> vec3<f32> {
    let grid = u32(params.d.z) + 1u;
    let index = (((b * grid + g) * grid + r) * 3u);
    return vec3<f32>(
        colour_lut[index],
        colour_lut[index + 1u],
        colour_lut[index + 2u]
    );
}

fn linearize_source_rgb(rgb16: vec3<u32>) -> vec3<f32> {
    let max_grid = params.d.z;
    let rgb = vec3<f32>(f32(rgb16.x), f32(rgb16.y), f32(rgb16.z));
    let coord = clamp(rgb / 65535.0, vec3<f32>(0.0), vec3<f32>(1.0)) * max_grid;
    let base = floor(coord);
    let fraction = coord - base;
    let r0 = u32(base.x);
    let g0 = u32(base.y);
    let b0 = u32(base.z);
    let max_index = u32(max_grid);
    let r1 = min(r0 + 1u, max_index);
    let g1 = min(g0 + 1u, max_index);
    let b1 = min(b0 + 1u, max_index);
    let c000 = colour_lut_value(r0, g0, b0);
    let c100 = colour_lut_value(r1, g0, b0);
    let c010 = colour_lut_value(r0, g1, b0);
    let c110 = colour_lut_value(r1, g1, b0);
    let c001 = colour_lut_value(r0, g0, b1);
    let c101 = colour_lut_value(r1, g0, b1);
    let c011 = colour_lut_value(r0, g1, b1);
    let c111 = colour_lut_value(r1, g1, b1);
    let c00 = mix(c000, c100, fraction.x);
    let c10 = mix(c010, c110, fraction.x);
    let c01 = mix(c001, c101, fraction.x);
    let c11 = mix(c011, c111, fraction.x);
    let c0 = mix(c00, c10, fraction.y);
    let c1 = mix(c01, c11, fraction.y);
    return mix(c0, c1, fraction.z);
}

fn source_at(x: u32, y: u32) -> vec3<f32> {
    let index = (y * u32(params.e.z) + x) * 2u;
    let rg = source_pixels[index];
    let b = source_pixels[index + 1u];
    let rgb16 = vec3<u32>(rg & 0xffffu, (rg >> 16u) & 0xffffu, b & 0xffffu);
    return linearize_source_rgb(rgb16);
}

fn sample_bilinear(center: vec2<f32>) -> vec3<f32> {
    let x = center.x - 0.5 - params.e.x;
    let y = center.y - 0.5 - params.e.y;
    let x0 = floor(x);
    let y0 = floor(y);
    let fx = x - x0;
    let fy = y - y0;
    let max_x = u32(max(params.e.z - 1.0, 0.0));
    let max_y = u32(max(params.e.w - 1.0, 0.0));
    let ix0 = u32(clamp(x0, 0.0, f32(max_x)));
    let iy0 = u32(clamp(y0, 0.0, f32(max_y)));
    let ix1 = u32(clamp(x0 + 1.0, 0.0, f32(max_x)));
    let iy1 = u32(clamp(y0 + 1.0, 0.0, f32(max_y)));
    let p00 = source_at(ix0, iy0);
    let p10 = source_at(ix1, iy0);
    let p01 = source_at(ix0, iy1);
    let p11 = source_at(ix1, iy1);
    let top = p00 * (1.0 - fx) + p10 * fx;
    let bottom = p01 * (1.0 - fx) + p11 * fx;
    return top * (1.0 - fy) + bottom * fy;
}

fn ewa_weight(radius: f32) -> f32 {
    let support = params.d.x;
    if (radius >= support) {
        return 0.0;
    }
    let position = clamp(radius / support, 0.0, 1.0) * f32(EWA_LUT_SIZE - 1u);
    let index = u32(floor(position));
    let fraction = position - f32(index);
    let w0 = ewa_lut[index];
    let w1 = ewa_lut[min(index + 1u, EWA_LUT_SIZE - 1u)];
    return w0 + (w1 - w0) * fraction;
}

fn sample_ewa(center: vec2<f32>, j: vec4<f32>) -> vec3<f32> {
    let j00 = j.x;
    let j01 = j.y;
    let j10 = j.z;
    let j11 = j.w;
    let det = j00 * j11 - j01 * j10;
    if (!(abs(det) >= 1e-18)) {
        return sample_bilinear(center);
    }
    let support = params.d.x;
    let extent_x = support * sqrt(j00 * j00 + j01 * j01);
    let extent_y = support * sqrt(j10 * j10 + j11 * j11);
    let min_x = i32(floor(center.x - extent_x - 0.5));
    let max_x = i32(ceil(center.x + extent_x - 0.5));
    let min_y = i32(floor(center.y - extent_y - 0.5));
    let max_y = i32(ceil(center.y + extent_y - 0.5));
    let x0 = max(max(min_x, 0), i32(params.e.x));
    let y0 = max(max(min_y, 0), i32(params.e.y));
    let x1 = min(min(max_x, i32(params.a.x) - 1), i32(params.e.x + params.e.z) - 1);
    let y1 = min(min(max_y, i32(params.a.y) - 1), i32(params.e.y + params.e.w) - 1);
    if (x0 > x1 || y0 > y1) {
        return vec3<f32>(0.0);
    }
    let inverse_det = 1.0 / det;
    var sum = vec3<f32>(0.0);
    var weight_sum = 0.0;
    for (var sy: i32 = y0; sy <= y1; sy = sy + 1) {
        let ey = f32(sy) + 0.5 - center.y;
        for (var sx: i32 = x0; sx <= x1; sx = sx + 1) {
            let ex = f32(sx) + 0.5 - center.x;
            let ux = (j11 * ex - j01 * ey) * inverse_det;
            let uy = (-j10 * ex + j00 * ey) * inverse_det;
            let radius = sqrt(ux * ux + uy * uy);
            if (radius >= support) {
                continue;
            }
            let weight = ewa_weight(radius);
            if (weight == 0.0) {
                continue;
            }
            sum += source_at(u32(sx) - u32(params.e.x), u32(sy) - u32(params.e.y)) * weight;
            weight_sum += weight;
        }
    }
    if (!(weight_sum > 0.0) || !(weight_sum < 3.4e38)) {
        return sample_bilinear(center);
    }
    return sum / weight_sum;
}

fn srgb8(value: f32, x: u32, y: u32) -> u32 {
    let v = clamp(value, 0.0, 1.0);
    let encoded = select(
        12.92 * v,
        1.055 * pow(v, 1.0 / 2.4) - 0.055,
        v > 0.0031308
    );
    let bayer = BAYER;
    let index = (y & 7u) * 8u + (x & 7u);
    let threshold = (f32(bayer[index]) + 0.5) / 64.0;
    return u32(clamp(floor(encoded * 255.0 + threshold), 0.0, 255.0));
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let out_w = u32(params.a.z);
    let out_h = u32(params.a.w);
    if (id.x >= out_w || id.y >= out_h) {
        return;
    }
    let gx = params.b.w + params.f.x + f32(id.x) + 0.5;
    let gy = params.c.x + params.f.y + f32(id.y) + 0.5;
    let center = lens_at(gx, gy);
    var color = vec3<f32>(0.0);
    if (center.x >= 0.0 && center.y >= 0.0 && center.x < params.a.x && center.y < params.a.y) {
        let eps = 1e-3;
        let pxp = lens_at(gx + eps, gy);
        let pxm = lens_at(gx - eps, gy);
        let pyp = lens_at(gx, gy + eps);
        let pym = lens_at(gx, gy - eps);
        let inv = 1.0 / (2.0 * eps);
        let j = vec4<f32>(
            (pxp.x - pxm.x) * inv,
            (pyp.x - pym.x) * inv,
            (pxp.y - pxm.y) * inv,
            (pyp.y - pym.y) * inv
        );
        color = sample_ewa(center, j);
    }
    let global_x = u32(params.f.x) + id.x;
    let global_y = u32(params.f.y) + id.y;
    let red = srgb8(color.x, global_x, global_y);
    let green = srgb8(color.y, global_x, global_y);
    let blue = srgb8(color.z, global_x, global_y);
    output_pixels[id.y * out_w + id.x] = red | (green << 8u) | (blue << 16u) | (255u << 24u);
}
