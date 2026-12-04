// SubFloor's spectrum and waterfall.
//
// The waterfall keeps every row at full FFT resolution (two f16 bins per u32) with the frequency
// it was measured at, so the picture is drawn from the data at whatever zoom and tuning the view
// has now: retuning shifts the history at once, and zooming in sharpens old rows rather than
// stretching them.

struct Uniforms {
    spec_rect: vec4<f32>,   // x, y, w, h in framebuffer pixels
    wf_rect: vec4<f32>,
    view: vec4<f32>,        // texture view start (hi, lo parts of the Hz value, on the column grid), span Hz, row px
    levels: vec4<f32>,      // waterfall floor dB, range dB, spectrum top dB, spectrum bottom dB
    bg_top: vec4<f32>,
    bg_bottom: vec4<f32>,
    line_col: vec4<f32>,
    fill_col: vec4<f32>,
    peak_col: vec4<f32>,
    wf: vec4<u32>,          // head (next row), depth, stride in words, rows filled
    misc: vec4<f32>,        // line width px, time s, dither, persistence on
    misc2: vec4<f32>,       // fill on, peak on, glow, persistence normalisation
    persist: vec4<u32>,     // persistence width, height
    misc3: vec4<f32>,       // persistence decay, scale (px per dp), waterfall gamma, pan fraction of a column
    wf2: vec4<u32>,         // texture line of the newest row, texture height, texture column of view x 0, width
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read> rows: array<u32>;
@group(0) @binding(2) var<storage, read> row_meta: array<vec4<f32>>;   // start hi, start lo, bin Hz, bins
@group(0) @binding(3) var<storage, read> trace: array<vec4<f32>>;  // live dB, peak dB, _, _ per column
@group(0) @binding(4) var<storage, read> colormap: array<vec4<f32>, 1024>;
@group(0) @binding(5) var<storage, read> persist_r: array<f32>;

@group(2) @binding(0) var wf_tex: texture_2d<f32>;

@group(1) @binding(0) var<uniform> uc: Uniforms;
@group(1) @binding(1) var<storage, read> trace_c: array<vec4<f32>>;
@group(1) @binding(2) var<storage, read_write> persist: array<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

// One triangle that covers the viewport.
@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> VsOut {
    var out: VsOut;
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn cmap(x: f32) -> vec3<f32> {
    let t = clamp(x, 0.0, 1.0) * 1023.0;
    let i = u32(floor(t));
    let j = min(i + 1u, 1023u);
    return mix(colormap[i].rgb, colormap[j].rgb, fract(t));
}

// Output levels per channel: 255, or 1023 on a 10-bit display (set when the pipeline is made).
override LEVELS: f32 = 255.0;

fn dither(pos: vec2<f32>) -> f32 {
    // Triangular noise of ±1 LSB: no banding in the long gradients.
    return (hash12(pos) + hash12(pos + vec2<f32>(17.3, 41.1)) - 1.0) / LEVELS * u.misc.z;
}

fn bin(row: u32, i: u32) -> f32 {
    let word = rows[row * u.wf.z + (i >> 1u)];
    let v = unpack2x16float(word);
    return select(v.x, v.y, (i & 1u) == 1u);
}

const EMPTY_DB: f32 = -999.0;

/// The level, in dB, of waterfall pixel column `x` for the row `age` rows old (EMPTY_DB where
/// there is no data).
fn waterfall_db(x: f32, age: u32) -> f32 {
    if (age >= u.wf.w) {
        return EMPTY_DB;
    }
    let depth = u.wf.y;
    let row = (u.wf.x + depth - 1u - age) % depth;
    let m = row_meta[row];
    let nb = m.w;
    let px_hz = u.view.z / u.wf_rect.z;
    // The pixel's left edge relative to the row's first bin, in two parts to keep f32 precise.
    let rel0 = (u.view.x - m.x) + (u.view.y - m.y) + x * px_hz;
    let b0 = rel0 / m.z;
    let b1 = (rel0 + px_hz) / m.z;
    if (b1 <= 0.0 || b0 >= nb || nb < 2.0) {
        return EMPTY_DB;
    }
    if (b1 - b0 <= 1.0) {
        // Zoomed in past the bins: interpolate between bin centres.
        let c = clamp((b0 + b1) * 0.5 - 0.5, 0.0, nb - 1.0);
        let i = u32(floor(c));
        return mix(bin(row, i), bin(row, min(i + 1u, u32(nb) - 1u)), fract(c));
    }
    // Several bins per pixel: their maximum, so narrow signals never vanish (at most 64 reads).
    let i0 = u32(max(floor(b0), 0.0));
    let i1 = u32(min(ceil(b1), nb));
    let stride = max(1u, (i1 - i0 + 63u) / 64u);
    var v = -400.0;
    for (var i = i0; i < i1; i += stride) {
        v = max(v, bin(row, i));
    }
    return v;
}

// Draws waterfall rows into the ring texture, as dB (levels and colours are applied when it is
// shown, so changing them costs nothing). The texture is a ring both ways:
// - texture line L holds the row (L − newest line) mod height rows old;
// - texture column C holds view column (C − base column) mod width.
// Only new rows, and the columns a pan uncovers, are drawn each frame.
@fragment
fn fs_waterfall_tex(in: VsOut) -> @location(0) vec4<f32> {
    let h = u.wf2.y;
    let w = u.wf2.w;
    let line = u32(floor(in.pos.y));
    let age = (line + h - u.wf2.x) % h;
    let x = (u32(floor(in.pos.x)) + w - u.wf2.z) % w;
    return vec4<f32>(waterfall_db(f32(x), age), 0.0, 0.0, 1.0);
}

// Shows the ring texture, newest row at the top, through the levels and the colour map.
@fragment
fn fs_waterfall_blit(in: VsOut) -> @location(0) vec4<f32> {
    let local = in.pos.xy - u.wf_rect.xy;
    let h = u.wf2.y;
    let w = u.wf2.w;
    let line = (u.wf2.x + u32(max(floor(local.y), 0.0))) % h;
    // The view sits a fraction of a column past the texture's grid: blend the two columns.
    let x = min(u32(max(floor(local.x), 0.0)), w - 1u);
    let x1 = min(x + 1u, w - 1u);
    let a = textureLoad(wf_tex, vec2<i32>(i32((x + u.wf2.z) % w), i32(line)), 0).r;
    let b = textureLoad(wf_tex, vec2<i32>(i32((x1 + u.wf2.z) % w), i32(line)), 0).r;
    var v = a;
    if (a > -900.0 && b > -900.0) {
        v = mix(a, b, u.misc3.w);
    } else if (u.misc3.w > 0.5) {
        v = b;
    }
    if (v < -900.0) {
        // No data here (outside what the row captured): a dim floor, not a black hole.
        return vec4<f32>(cmap(0.035) + dither(in.pos.xy), 1.0);
    }
    let level = pow(clamp((v - u.levels.x) / u.levels.y, 0.0, 1.0), u.misc3.z);
    return vec4<f32>(cmap(level) + dither(in.pos.xy), 1.0);
}

fn y_of(db: f32, h: f32) -> f32 {
    return (u.levels.z - db) / (u.levels.z - u.levels.w) * h;
}

fn seg_dist(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let t = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * t);
}

@fragment
fn fs_spectrum(in: VsOut) -> @location(0) vec4<f32> {
    let local = in.pos.xy - u.spec_rect.xy;
    let w = u.spec_rect.z;
    let h = u.spec_rect.w;
    let n = i32(w);
    let col = clamp(i32(floor(local.x)), 0, n - 1);
    let cl = max(col - 1, 0);
    let cr = min(col + 1, n - 1);

    var color = mix(u.bg_top.rgb, u.bg_bottom.rgb, clamp(local.y / h, 0.0, 1.0));

    // Persistence: how often the trace has passed through this pixel lately.
    if (u.misc.w > 0.5) {
        let py = u32(clamp(floor(local.y), 0.0, f32(u.persist.y - 1u)));
        let d = persist_r[u32(col) + py * u.persist.x] * u.misc2.w;
        let k = clamp(log2(1.0 + d * 60.0) / log2(61.0), 0.0, 1.0);
        color = mix(color, cmap(0.15 + 0.85 * k), smoothstep(0.0, 0.08, k));
    }

    let yc = y_of(trace[col].x, h);
    let yl = y_of(trace[cl].x, h);
    let yr = y_of(trace[cr].x, h);
    let x0 = f32(col) + 0.5;

    // The fill under the trace: strongest just below it, fading towards the floor.
    if (u.misc2.x > 0.5 && local.y > yc) {
        let depth = (local.y - yc) / h;
        let a = u.fill_col.a * (0.25 + 0.75 * exp(-depth * 5.0)) * select(1.0, 0.35, u.misc.w > 0.5);
        color = mix(color, u.fill_col.rgb, a);
    }

    let p = local;
    let lw = u.misc.x;
    // The peak-hold trace, thin and quiet.
    if (u.misc2.y > 0.5) {
        let pc = y_of(trace[col].y, h);
        let pl = y_of(trace[cl].y, h);
        let pr = y_of(trace[cr].y, h);
        let dp = min(seg_dist(p, vec2<f32>(x0 - 1.0, pl), vec2<f32>(x0, pc)),
                     seg_dist(p, vec2<f32>(x0, pc), vec2<f32>(x0 + 1.0, pr)));
        let cov = clamp(lw * 0.35 + 0.5 - dp, 0.0, 1.0);
        color = mix(color, u.peak_col.rgb, cov * u.peak_col.a);
    }

    // The live trace: an anti-aliased line with a soft glow.
    let d = min(seg_dist(p, vec2<f32>(x0 - 1.0, yl), vec2<f32>(x0, yc)),
                seg_dist(p, vec2<f32>(x0, yc), vec2<f32>(x0 + 1.0, yr)));
    let glow = exp(-(d * d) / (lw * lw * 5.0)) * u.misc2.z;
    color = color + u.line_col.rgb * glow * 0.35;
    let cov = clamp(lw * 0.5 + 0.5 - d, 0.0, 1.0);
    color = mix(color, u.line_col.rgb, cov * u.line_col.a);

    return vec4<f32>(color + dither(in.pos.xy), 1.0);
}

// Persistence: one invocation per column; decays the column, then adds where the trace passes.
@compute @workgroup_size(64)
fn cs_persist(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = uc.persist.x;
    let h = uc.persist.y;
    let x = id.x;
    if (x >= w) {
        return;
    }
    let fh = f32(h);
    let yv = (uc.levels.z - trace_c[x].x) / (uc.levels.z - uc.levels.w) * fh;
    let yl = (uc.levels.z - trace_c[max(x, 1u) - 1u].x) / (uc.levels.z - uc.levels.w) * fh;
    let yr = (uc.levels.z - trace_c[min(x + 1u, w - 1u)].x) / (uc.levels.z - uc.levels.w) * fh;
    let lo = min(yv, min((yv + yl) * 0.5, (yv + yr) * 0.5));
    let hi = max(yv, max((yv + yl) * 0.5, (yv + yr) * 0.5));
    let decay = uc.misc3.x;
    for (var y = 0u; y < h; y++) {
        let i = x + y * w;
        var v = persist[i] * decay;
        let fy = f32(y);
        if (fy + 1.0 >= lo && fy <= hi + 1.0) {
            v += 1.0;
        }
        persist[i] = v;
    }
}
